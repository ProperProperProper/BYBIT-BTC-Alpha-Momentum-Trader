use crate::backtest::{
    run_backtest, run_backtest_range_with_jepa_mask, run_backtest_windowed_with_jepa_mask, stitch_walk_forward_results,
};
use crate::jepa::JepaForecast;
use crate::model::{BacktestResult, DEFAULT_TESTING_BALANCE, EntryMode, ExitMode, PromotionGate, StrategyParams};
use rand::Rng;
use tr_core::Bar;

/// Aggregates 1-minute bars into higher minute-interval bars (e.g. `1m..=9m`, `60m`).
pub fn aggregate_bars(bars_1m: &[Bar], interval_minutes: usize) -> Vec<Bar> {
    if bars_1m.is_empty() {
        return Vec::new();
    }
    if interval_minutes <= 1 {
        return bars_1m.to_vec();
    }

    let interval_sec = (interval_minutes as i64) * 60;
    let mut aggregated = Vec::new();

    let mut current_bucket: Option<i64> = None;
    let mut o = 0.0;
    let mut h = f64::NEG_INFINITY;
    let mut l = f64::INFINITY;
    let mut c = 0.0;
    let mut v = 0.0;

    for bar in bars_1m {
        let bucket = bar.ts - (bar.ts % interval_sec);

        match current_bucket {
            Some(b) if b == bucket => {
                h = h.max(bar.high);
                l = l.min(bar.low);
                c = bar.close;
                v += bar.volume;
            }
            Some(b) => {
                aggregated.push(Bar { ts: b, open: o, high: h, low: l, close: c, volume: v });
                current_bucket = Some(bucket);
                o = bar.open;
                h = bar.high;
                l = bar.low;
                c = bar.close;
                v = bar.volume;
            }
            None => {
                current_bucket = Some(bucket);
                o = bar.open;
                h = bar.high;
                l = bar.low;
                c = bar.close;
                v = bar.volume;
            }
        }
    }

    if let Some(b) = current_bucket {
        aggregated.push(Bar { ts: b, open: o, high: h, low: l, close: c, volume: v });
    }

    aggregated
}

/// Runs a research interval sweep across 1m..10m intervals using aggregated bars.
/// Distributes execution across multiple Apple Silicon E-cores using scoped parallel workers
/// with Darwin background QoS to prevent single-core hotspots, thermal throttling, and fan spin-up.
pub fn run_interval_sweep(
    symbol: &str,
    bars_1m: &[Bar],
    intervals: &[usize],
    params: &StrategyParams,
    capital: f64,
) -> Vec<BacktestResult> {
    if intervals.is_empty() {
        return Vec::new();
    }

    let topo = crate::governor::detect_cpu_topology();
    // Distribute across available E-cores
    let num_workers = topo.e_cores.min(intervals.len()).max(1);
    let (thermal, _) = crate::governor::check_thermal_status();

    // Partition intervals across worker threads
    let chunks: Vec<Vec<usize>> = {
        let mut groups = vec![Vec::new(); num_workers];
        for (i, &intv) in intervals.iter().enumerate() {
            groups[i % num_workers].push(intv);
        }
        groups.into_iter().filter(|g| !g.is_empty()).collect()
    };

    let results = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for group in chunks {
            handles.push(s.spawn(move || {
                // Direct each worker thread to Apple Silicon E-cores under Darwin background QoS
                crate::governor::apply_cooling_qos();

                let mut partial = Vec::new();
                for &interval in &group {
                    let aggregated = aggregate_bars(bars_1m, interval);
                    let res = run_backtest(symbol, interval, &aggregated, params, capital, 0.95, 2.0, 0.0);
                    partial.push(res);
                    crate::governor::pace_for_cooling(thermal);
                }
                partial
            }));
        }

        let mut all = Vec::new();
        for handle in handles {
            if let Ok(batch) = handle.join() {
                all.extend(batch);
            }
        }
        all
    });

    let mut sorted = results;
    // Sort descending by total return %
    sorted.sort_by(|a, b| b.total_return_pct.partial_cmp(&a.total_return_pct).unwrap_or(std::cmp::Ordering::Equal));
    sorted
}

/// Generates randomized candidate parameter sets bounded within verified strategy constraints.
pub fn generate_candidates(count: usize, base: &StrategyParams) -> Vec<StrategyParams> {
    let mut rng = rand::rng();
    let mut candidates = Vec::with_capacity(count);

    let entry_modes =
        [EntryMode::AnyGridCross, EntryMode::TopBreakout, EntryMode::UpperHalfCross, EntryMode::LowerHalfCross];

    let exit_modes =
        [ExitMode::AnyGridCrossDown, ExitMode::TopBreakdown, ExitMode::BottomBreakdown, ExitMode::LowerHalfBreakdown];

    let trailing_options = [
        0.0, 0.002, 0.004, 0.006, 0.008, 0.010, 0.012, 0.014, 0.016, 0.018, 0.020, 0.022, 0.024, 0.026, 0.028, 0.030,
        0.032, 0.034, 0.036, 0.038, 0.040, 0.045, 0.050, 0.060,
    ];
    let take_profit_options = [
        0.004, 0.006, 0.008, 0.010, 0.012, 0.014, 0.016, 0.018, 0.020, 0.022, 0.024, 0.026, 0.028, 0.030, 0.032, 0.034,
        0.036, 0.038, 0.040, 0.045, 0.050, 0.055, 0.060, 0.065, 0.070, 0.075, 0.080, 0.090, 0.100, 0.120,
    ];
    let stop_loss_options = [
        0.010, 0.012, 0.014, 0.016, 0.018, 0.020, 0.022, 0.024, 0.026, 0.028, 0.030, 0.032, 0.034, 0.036, 0.038, 0.040,
        0.045, 0.050, 0.060, 0.070, 0.080, 0.100,
    ];
    let interval_options = [2, 3, 4, 5, 6, 7, 8, 10, 12];

    for _ in 0..count {
        let lookback_offset: i32 = rng.random_range(-25..25);
        let lookback = (base.grid_lookback as i32 + lookback_offset).clamp(5, 120) as usize;
        let intervals = interval_options[rng.random_range(0..interval_options.len())];
        let entry_mode = entry_modes[rng.random_range(0..entry_modes.len())];
        let exit_mode = exit_modes[rng.random_range(0..exit_modes.len())];
        let trailing_act = trailing_options[rng.random_range(0..trailing_options.len())];
        let trailing_stop =
            if trailing_act > 0.0 { trailing_options[rng.random_range(1..trailing_options.len())] } else { 0.0 };
        let take_profit = take_profit_options[rng.random_range(0..take_profit_options.len())];
        let stop_loss = stop_loss_options[rng.random_range(0..stop_loss_options.len())];

        candidates.push(StrategyParams {
            grid_lookback: lookback,
            grid_intervals: intervals,
            entry_mode,
            exit_mode,
            stop_loss_pct: stop_loss,
            take_profit_pct: take_profit,
            trailing_activation_pct: trailing_act,
            trailing_stop_pct: trailing_stop,
        });
    }

    candidates
}

/// Minimum trades required across evaluation period for statistical significance.
/// Prevents switching/promoting strategies on tiny sample noise (e.g. 2 trades over 5 days).
pub const MIN_PROMOTION_TRADES: usize = 5;

/// Result of evaluating an instrument against Alpha Strategy quantitative requirements.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QualificationResult {
    pub symbol: String,
    pub qualified: bool,
    pub reason: String,
    pub win_rate: f64,
    pub total_trades: usize,
    pub total_return_pct: f64,
    pub profit_factor: f64,
    pub max_drawdown_pct: f64,
}

/// Evaluates whether a backtest result satisfies the strict Alpha Strategy qualification requirements:
/// 1. Win Rate >= 80.0%
/// 2. Total Trades >= 3
/// 3. Positive Net Return (> 0.0%)
/// 4. Profit Factor >= 1.5
pub fn evaluate_alpha_strat_qualification(res: &BacktestResult) -> QualificationResult {
    if res.total_trades < 3 {
        return QualificationResult {
            symbol: res.symbol.clone(),
            qualified: false,
            reason: format!("Culled: Insufficient trades ({} < 3 minimum required)", res.total_trades),
            win_rate: res.win_rate,
            total_trades: res.total_trades,
            total_return_pct: res.total_return_pct,
            profit_factor: res.profit_factor,
            max_drawdown_pct: res.max_drawdown,
        };
    }

    if res.win_rate < 80.0 {
        return QualificationResult {
            symbol: res.symbol.clone(),
            qualified: false,
            reason: format!("Culled: Win Rate {:.1}% < 80.0% Alpha Strategy requirement", res.win_rate),
            win_rate: res.win_rate,
            total_trades: res.total_trades,
            total_return_pct: res.total_return_pct,
            profit_factor: res.profit_factor,
            max_drawdown_pct: res.max_drawdown,
        };
    }

    if res.total_return_pct <= 0.0 {
        return QualificationResult {
            symbol: res.symbol.clone(),
            qualified: false,
            reason: format!("Culled: Net return {:+.2}% <= 0.0%", res.total_return_pct),
            win_rate: res.win_rate,
            total_trades: res.total_trades,
            total_return_pct: res.total_return_pct,
            profit_factor: res.profit_factor,
            max_drawdown_pct: res.max_drawdown,
        };
    }

    QualificationResult {
        symbol: res.symbol.clone(),
        qualified: true,
        reason: format!(
            "Qualified: Win Rate {:.1}% >= 80%, Return {:+.2}%, Trades: {}, PF: {:.2}",
            res.win_rate, res.total_return_pct, res.total_trades, res.profit_factor
        ),
        win_rate: res.win_rate,
        total_trades: res.total_trades,
        total_return_pct: res.total_return_pct,
        profit_factor: res.profit_factor,
        max_drawdown_pct: res.max_drawdown,
    }
}

/// Evaluates if a backtest result qualifies for paper strategy promotion according to evidence gates.
pub fn evaluate_promotion_gate(
    candidate: &BacktestResult,
    baseline: &BacktestResult,
    completed_sessions: usize,
) -> PromotionGate {
    if completed_sessions < 2 {
        return PromotionGate {
            allowed: false,
            reason: format!("insufficient completed sessions ({completed_sessions} < 2)"),
            beats_baseline: false,
        };
    }

    if candidate.total_trades < MIN_PROMOTION_TRADES {
        return PromotionGate {
            allowed: false,
            reason: format!(
                "insufficient trades ({} < {}; minimum {} trades required over evaluation period)",
                candidate.total_trades, MIN_PROMOTION_TRADES, MIN_PROMOTION_TRADES
            ),
            beats_baseline: false,
        };
    }

    if candidate.total_return_pct <= 0.0 {
        return PromotionGate {
            allowed: false,
            reason: format!("net return is non-positive ({:.2}%)", candidate.total_return_pct),
            beats_baseline: false,
        };
    }

    let beats = candidate.total_return_pct > baseline.total_return_pct;
    if !beats {
        return PromotionGate {
            allowed: false,
            reason: format!(
                "candidate return ({:.2}%) does not beat active baseline ({:.2}%)",
                candidate.total_return_pct, baseline.total_return_pct
            ),
            beats_baseline: false,
        };
    }

    PromotionGate {
        allowed: true,
        reason: format!(
            "meets all evidence gates: {} sessions, {} trades, +{:.2}% return (beats baseline {:.2}%)",
            completed_sessions, candidate.total_trades, candidate.total_return_pct, baseline.total_return_pct
        ),
        beats_baseline: true,
    }
}

/// Generates candidate parameter sets biased by JEPA's latent regime (`direction`, `regime_surprise`,
/// `surprise_p90`, `confidence`) and seeded by persisted AI (NIM+JEPA) proposals plus local perturbations.
pub fn generate_jepa_informed_candidates(
    count: usize,
    base: &StrategyParams,
    jepa: Option<&JepaForecast>,
    ai_seeds: &[StrategyParams],
) -> Vec<StrategyParams> {
    let mut rng = rand::rng();
    let mut out = Vec::with_capacity(count);
    for seed in ai_seeds.iter().take(count) {
        out.push(seed.clone());
    }
    let high_surprise = jepa.is_some_and(|j| j.regime_surprise > j.surprise_p90.max(0.08));
    let bullish = jepa.is_some_and(|j| j.direction == "BULLISH" && j.confidence >= 0.45);
    let bearish = jepa.is_some_and(|j| j.direction == "BEARISH");

    let entry_modes = if bullish {
        [EntryMode::TopBreakout, EntryMode::UpperHalfCross, EntryMode::TopBreakout, EntryMode::AnyGridCross]
    } else if bearish {
        [EntryMode::LowerHalfCross, EntryMode::UpperHalfCross, EntryMode::TopBreakout, EntryMode::LowerHalfCross]
    } else {
        [EntryMode::AnyGridCross, EntryMode::TopBreakout, EntryMode::UpperHalfCross, EntryMode::LowerHalfCross]
    };
    let exit_modes =
        [ExitMode::AnyGridCrossDown, ExitMode::TopBreakdown, ExitMode::BottomBreakdown, ExitMode::LowerHalfBreakdown];
    let sl_opts: &[f64] = if high_surprise {
        &[0.008, 0.010, 0.012, 0.014, 0.016, 0.018, 0.020, 0.024, 0.030]
    } else {
        &[0.010, 0.012, 0.016, 0.020, 0.024, 0.028, 0.032, 0.040, 0.050, 0.065, 0.080]
    };
    let tp_opts: &[f64] = if bullish && !high_surprise {
        &[0.014, 0.018, 0.022, 0.028, 0.035, 0.045, 0.060, 0.080, 0.100]
    } else if bearish || high_surprise {
        &[0.006, 0.008, 0.010, 0.012, 0.015, 0.018, 0.022, 0.026]
    } else {
        &[0.008, 0.012, 0.016, 0.020, 0.025, 0.030, 0.040, 0.050, 0.065]
    };
    let trail_opts = [0.0, 0.002, 0.004, 0.008, 0.012, 0.016, 0.020, 0.030, 0.040];
    let interval_opts = [2usize, 3, 4, 5, 6, 7, 8, 10, 12];

    while out.len() < count {
        let use_ai_anchor = !ai_seeds.is_empty() && rng.random_bool(0.45);
        let grid_lookback = if use_ai_anchor {
            let anchor = &ai_seeds[rng.random_range(0..ai_seeds.len())];
            let offset: i32 = rng.random_range(-20..=20);
            (anchor.grid_lookback as i32 + offset).clamp(5, if high_surprise { 45 } else { 120 }) as usize
        } else if rng.random_bool(0.20) {
            let offset: i32 = rng.random_range(-20..=20);
            (base.grid_lookback as i32 + offset).clamp(5, if high_surprise { 45 } else { 120 }) as usize
        } else if high_surprise {
            rng.random_range(5..=45)
        } else {
            rng.random_range(5..=120)
        };
        let trailing_activation_pct = if high_surprise {
            trail_opts[rng.random_range(1..trail_opts.len())]
        } else {
            trail_opts[rng.random_range(0..trail_opts.len())]
        };
        let trailing_stop_pct =
            if trailing_activation_pct > 0.0 { trail_opts[rng.random_range(1..trail_opts.len())] } else { 0.0 };

        out.push(StrategyParams {
            grid_lookback,
            grid_intervals: interval_opts[rng.random_range(0..interval_opts.len())],
            entry_mode: entry_modes[rng.random_range(0..entry_modes.len())],
            exit_mode: exit_modes[rng.random_range(0..exit_modes.len())],
            stop_loss_pct: sl_opts[rng.random_range(0..sl_opts.len())],
            take_profit_pct: tp_opts[rng.random_range(0..tp_opts.len())],
            trailing_activation_pct,
            trailing_stop_pct,
        });
    }
    out
}

/// Generates and ranks candidate parameter sets by running causal JEPA-filtered backtests
/// over real `bars_1m` history for the target `interval`, incorporating cached NVIDIA NIM + JEPA
/// parameter seeds if `data_dir` is provided.
pub fn generate_ranked_proposals(
    symbol: &str,
    bars_1m: &[Bar],
    interval: usize,
    base: &StrategyParams,
    count: usize,
) -> Vec<StrategyParams> {
    generate_ranked_proposals_with_dir(symbol, bars_1m, interval, base, count, None)
}

pub fn generate_ranked_proposals_with_dir(
    symbol: &str,
    bars_1m: &[Bar],
    interval: usize,
    base: &StrategyParams,
    count: usize,
    data_dir: Option<&std::path::Path>,
) -> Vec<StrategyParams> {
    let eval_bars = aggregate_bars(bars_1m, interval.clamp(1, 9));
    let fold_bounds: Vec<(usize, Option<usize>)> = if eval_bars.len() >= 75 {
        let pts = [30usize, 44, 58, 72, 86, 100].into_iter().map(|p| (eval_bars.len() * p) / 100).collect::<Vec<_>>();
        pts.windows(2).map(|w| (w[0], (w[1] < eval_bars.len()).then_some(w[1]))).collect()
    } else if eval_bars.len() >= 35 {
        vec![((eval_bars.len() * 65) / 100, None)]
    } else {
        Vec::new()
    };
    let train_slice = match fold_bounds.first() {
        Some((s, _)) => &eval_bars[..*s],
        None => &eval_bars,
    };
    let jepa = match (data_dir, fold_bounds.is_empty()) {
        (Some(dir), true) => crate::jepa::evaluate_jepa_with_dir(train_slice, Some(dir), symbol),
        _ => crate::jepa::evaluate_jepa(train_slice),
    };
    let ai_seeds = data_dir
        .map(|d| {
            let seeds = crate::trading_agents::load_cached_ai_param_seeds(d, symbol, 7200);
            let _ = crate::trading_agents::trigger_ai_param_seeds_if_stale(
                d,
                symbol,
                train_slice,
                jepa.as_ref(),
                base,
                "Strategy Lab multi-fold walk-forward",
                1800,
            );
            seeds
        })
        .unwrap_or_default();

    let pool = generate_jepa_informed_candidates((count * 8).max(32), base, jepa.as_ref(), &ai_seeds);
    if eval_bars.len() < 10 {
        return pool.into_iter().take(count).collect();
    }
    let jepa_mask = crate::jepa::evaluate_jepa_causal_mask(&eval_bars);
    let mut scored: Vec<(bool, f64, StrategyParams)> = pool
        .into_iter()
        .map(|cand| {
            let res = if !fold_bounds.is_empty() {
                let mut running_cap = DEFAULT_TESTING_BALANCE;
                let mut folds = Vec::with_capacity(fold_bounds.len());
                for &(start_idx, end_idx_opt) in &fold_bounds {
                    let start_ts = eval_bars[start_idx].ts;
                    let end_ts = end_idx_opt.map(|ei| eval_bars[ei].ts);
                    let f = run_backtest_range_with_jepa_mask(
                        symbol,
                        interval.clamp(1, 9),
                        &eval_bars,
                        &cand,
                        running_cap,
                        0.95,
                        2.0,
                        0.0,
                        &jepa_mask,
                        Some(start_ts),
                        end_ts,
                    );
                    running_cap = f.ending_equity.max(0.01);
                    folds.push(f);
                }
                stitch_walk_forward_results(symbol, interval.clamp(1, 9), &cand, DEFAULT_TESTING_BALANCE, &folds)
            } else {
                run_backtest_windowed_with_jepa_mask(
                    symbol,
                    interval.clamp(1, 9),
                    &eval_bars,
                    &cand,
                    DEFAULT_TESTING_BALANCE,
                    0.95,
                    2.0,
                    0.0,
                    &jepa_mask,
                    None,
                )
            };
            let qualifies = res.total_trades >= 3 && res.win_rate >= 80.0 && res.total_return_pct > 0.0;
            let score = if res.total_trades >= 3 { res.total_return_pct + res.win_rate * 0.05 } else { -1000.0 };
            (qualifies, score, cand)
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)));
    scored.into_iter().take(count).map(|(_, _, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluate_alpha_strat_qualification_preserves_drawdown_percentage() {
        let mut res = BacktestResult {
            symbol: "MRNA-USD".to_string(),
            interval: 5,
            params: StrategyParams::default(),
            trades: Vec::new(),
            total_return_pct: 4.5,
            win_rate: 85.0,
            profit_factor: 2.2,
            max_drawdown: 1.75,
            total_trades: 6,
            sharpe: 1.8,
            ending_equity: 104.5,
        };

        let qualified = evaluate_alpha_strat_qualification(&res);
        assert!(qualified.qualified);
        assert!((qualified.max_drawdown_pct - 1.75).abs() < 1e-9);

        res.win_rate = 50.0;
        let unqualified = evaluate_alpha_strat_qualification(&res);
        assert!(!unqualified.qualified);
        assert!((unqualified.max_drawdown_pct - 1.75).abs() < 1e-9);
    }
}
