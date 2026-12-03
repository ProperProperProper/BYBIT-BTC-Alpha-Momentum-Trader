use std::path::{Path, PathBuf};
use tr_data::AsxClient;
use tr_strategy::{EntryMode, ExitMode, StrategyParams, load_symbol_strategy, run_backtest};

fn get_repo_root() -> PathBuf {
    if Path::new("strategies").exists() {
        PathBuf::from(".")
    } else if Path::new("../strategies").exists() {
        PathBuf::from("..")
    } else if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let p = PathBuf::from(manifest);
        if p.join("strategies").exists() {
            p
        } else if p.parent().map(|parent| parent.join("strategies").exists()).unwrap_or(false) {
            p.parent().unwrap().to_path_buf()
        } else {
            PathBuf::from(".")
        }
    } else {
        PathBuf::from(".")
    }
}

#[tokio::test]
async fn test_run_asx_portfolio_backtests() {
    let root = get_repo_root();
    let client = AsxClient::default();

    let symbols = vec!["AU.CSL", "AU.MQG", "AU.WBC"];

    println!(
        "\n========================================================================================================="
    );
    println!(
        "          OFFICIAL RUST CAUSAL NEXT-BAR BACKTEST: ASX ALPHA BASKET (CUSTOM DAILY TIMEFRAME)             "
    );
    println!(
        "========================================================================================================="
    );
    println!(
        "{:<9} | {:<5} | {:<7} | {:<12} | {:<7} | {:<8} | {:<7} | {:<8} | {:<12}",
        "Symbol", "TF", "Bars", "Return (%)", "Trades", "WinRate", "ProfitF", "MaxDD(%)", "End Equity"
    );
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );

    let mut total_portfolio_return = 0.0;
    let mut valid_count = 0;

    for sym in &symbols {
        let bars = match client.fetch_hourly_history(sym, 5000).await {
            Ok(b) if !b.is_empty() => b,
            Err(e) => {
                println!("{:<9} | {:<5} | {:<7} | ERROR: {e}", sym, "CD", 0);
                continue;
            }
            Ok(_) => {
                println!("{:<9} | {:<5} | {:<7} | EMPTY BARS", sym, "CD", 0);
                continue;
            }
        };

        // Aggregate hourly bars into Custom Daily candles: ignores last hour (16:00), aggregates 10:00 to 15:00
        let daily_bars = tr_core::aggregate_custom_daily(&bars);

        let strat = match load_symbol_strategy(&root, sym) {
            Ok(s) => s,
            Err(_) => {
                println!("{:<9} | {:<5} | {:<7} | MISSING STRATEGY CONFIG", sym, "CD", daily_bars.len());
                continue;
            }
        };

        // Run the Rust backtest: $200k in MemberDirect ($250k super balance divided according to MemberDirect rules):
        // 20% max per individual share ($50,000 AUD capital), 2 bps slippage, AustralianSuper MemberDirect brokerage
        let result =
            run_backtest(sym, 360, &daily_bars, &strat.params, tr_strategy::DEFAULT_TESTING_BALANCE, 0.95, 2.0, 0.0);

        println!(
            "{:<9} | {:<5} | {:<7} | {:>+10.2}% | {:>7} | {:>7.1}% | {:>7.2} | {:>7.2}% | ${:>11.2}",
            sym,
            "CD",
            daily_bars.len(),
            result.total_return_pct,
            result.total_trades,
            result.win_rate,
            result.profit_factor,
            result.max_drawdown * 100.0,
            result.ending_equity,
        );

        if !result.trades.is_empty() {
            println!("   ↳ Sample Trades for {}:", sym);
            for (idx, t) in result.trades.iter().take(3).enumerate() {
                let entry_dt = chrono::DateTime::from_timestamp(t.entry_time.parse::<i64>().unwrap_or(0), 0)
                    .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or(t.entry_time.clone());
                let exit_dt = chrono::DateTime::from_timestamp(t.exit_time.parse::<i64>().unwrap_or(0), 0)
                    .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or(t.exit_time.clone());
                println!(
                    "     [{}] {} -> {}: Entry ${:.2}, Exit ${:.2} ({:+.2}%) [{}]",
                    idx + 1,
                    entry_dt,
                    exit_dt,
                    t.entry_price,
                    t.exit_price,
                    t.return_pct,
                    t.reason
                );
            }
        }

        total_portfolio_return += result.total_return_pct;
        valid_count += 1;
        assert!(result.ending_equity > 0.0);
    }

    println!(
        "========================================================================================================="
    );
    if valid_count > 0 {
        let avg_ret = total_portfolio_return / (valid_count as f64);
        println!("  AVERAGE BASKET RETURN: {:+.2}% across {} tested ASX instruments", avg_ret, valid_count);
    }
    println!(
        "=========================================================================================================\n"
    );
}

#[tokio::test]
#[ignore = "Exhaustive 5.39M combination parameter sweep across symbols"]
async fn test_optimize_asx_parameters() {
    let client = AsxClient::default();
    let root = get_repo_root();
    let symbols = vec!["AU.CSL", "AU.MQG", "AU.WBC"];

    println!(
        "\n========================================================================================================="
    );
    println!(
        "          GRID PARAMETER OPTIMIZATION: ASX CUSTOM DAILY MOMENTUM COMPOUNDERS                              "
    );
    println!(
        "========================================================================================================="
    );

    for sym in symbols {
        let bars = match client.fetch_hourly_history(sym, 5000).await {
            Ok(b) if !b.is_empty() => b,
            _ => continue,
        };
        let daily_bars = tr_core::aggregate_custom_daily(&bars);

        // Broadened search grid testing previously omitted parameters:
        // 1. Grid intervals (previously fixed at 4): now testing [2, 3, 4, 5, 6]
        let grid_intervals_list = [2, 3, 4, 5, 6];
        // 2. Lookbacks: broadened [5, 8, 10, 12, 15, 20, 25]
        let lookbacks = [5, 8, 10, 12, 15, 20, 25];
        // 3. Entry modes: now testing all 4 modes (including LowerHalfCross, previously omitted)
        let entry_modes =
            [EntryMode::TopBreakout, EntryMode::UpperHalfCross, EntryMode::AnyGridCross, EntryMode::LowerHalfCross];
        // 4. Exit modes: now testing all 4 modes (including BottomBreakdown, previously omitted)
        let exit_modes = [
            ExitMode::TopBreakdown,
            ExitMode::LowerHalfBreakdown,
            ExitMode::AnyGridCrossDown,
            ExitMode::BottomBreakdown,
        ];
        // 5. Take Profit: broadened 1.6% to 10.0% in 0.2% increments (0.002 step)
        let tps: Vec<f64> = (8..=50).step_by(1).map(|i| (i as f64) * 0.002).collect();
        // 6. Stop Loss: broadened 1.6% to 7.0% in 0.2% increments (0.002 step)
        let sls: Vec<f64> = (8..=35).step_by(1).map(|i| (i as f64) * 0.002).collect();
        // 7. Trailing Activation and Stop ratios (previously hardcoded at 0.5x):
        //    Now testing trailing off (0.0), tight (0.3x), standard (0.5x), wide (0.7x)
        let trailing_ratios = [0.0, 0.3, 0.5, 0.7];
        // 8. Open Delays (previously fixed at 0): now testing [0, 5]
        let open_delays = [0, 5];

        let mut best_return = -999.0;
        let mut best_params = StrategyParams::default();
        let mut best_trades = 0;
        let mut best_winrate = 0.0;
        let mut best_pf = 0.0;

        for &gi in &grid_intervals_list {
            for &lb in &lookbacks {
                for entry in &entry_modes {
                    for exit in &exit_modes {
                        for &tp in &tps {
                            for &sl in &sls {
                                for &tr in &trailing_ratios {
                                    for &delay in &open_delays {
                                        let params = StrategyParams {
                                            grid_lookback: lb,
                                            grid_intervals: gi,
                                            entry_mode: *entry,
                                            exit_mode: *exit,
                                            open_delay_minutes: delay,
                                            stop_loss_pct: sl,
                                            take_profit_pct: tp,
                                            trailing_activation_pct: tp * tr,
                                            trailing_stop_pct: if tr > 0.0 { sl * tr } else { 0.0 },
                                        };

                                        let res = run_backtest(
                                            sym,
                                            360,
                                            &daily_bars,
                                            &params,
                                            tr_strategy::DEFAULT_TESTING_BALANCE,
                                            0.95,
                                            2.0,
                                            0.0,
                                        );
                                        if res.total_trades >= 3 {
                                            let qualifies = res.win_rate >= 80.0;
                                            let current_qualifies = best_winrate >= 80.0;
                                            if (qualifies && !current_qualifies)
                                                || (qualifies == current_qualifies
                                                    && res.total_return_pct > best_return)
                                            {
                                                best_return = res.total_return_pct;
                                                best_params = params;
                                                best_trades = res.total_trades;
                                                best_winrate = res.win_rate;
                                                best_pf = res.profit_factor;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        println!(
            "Symbol: {:<8} | Return: {:>+6.2}% | Trades: {:>2} | WinRate: {:>5.1}% | ProfitF: {:>5.2}",
            sym, best_return, best_trades, best_winrate, best_pf
        );
        println!(
            "   Optimal: lookback={}, entry={:?}, exit={:?}, TP={:.1}%, SL={:.1}%, TrailingAct={:.1}%, TrailingStop={:.1}%",
            best_params.grid_lookback,
            best_params.entry_mode,
            best_params.exit_mode,
            best_params.take_profit_pct * 100.0,
            best_params.stop_loss_pct * 100.0,
            best_params.trailing_activation_pct * 100.0,
            best_params.trailing_stop_pct * 100.0
        );

        if best_return > 0.0 {
            let config = tr_strategy::SymbolPaperConfig {
                symbol: sym.to_string(),
                interval: 360,
                mode: "SIMULATE".into(),
                params: best_params,
                run_id: format!("{}-MOMENTUM-OPT-20261129", sym.replace('.', "-")),
                updated_at: chrono::Utc::now().to_rfc3339(),
            };
            let _ = tr_strategy::save_symbol_strategy(&root, &config);
        }
    }
    println!(
        "=========================================================================================================\n"
    );
}

#[tokio::test]
async fn test_sweep_and_cull_members_direct_universe() {
    let temp_dir =
        std::env::temp_dir().join(format!("tr_sweep_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
    let _ = std::fs::create_dir_all(&temp_dir);
    let client = AsxClient::default();
    let mut bot = tr_strategy::PaperTradingBot::new(client.clone(), temp_dir.clone());

    // Candidates across all 3 MemberDirect categories & diverse industries:
    // Healthcare (CSL), Financials (MQG, WBC, CBA, ANZ), Cyclical Miners (BHP, RIO),
    // Pre-Approved ETFs (VAS, IVV, QUAL), Approved LICs (AFI, SOL)
    let candidate_tickers = vec![
        "AU.CSL", "AU.MQG", "AU.WBC", "AU.CBA", "AU.ANZ", "AU.BHP", "AU.RIO", "AU.VAS", "AU.IVV", "AU.QUAL", "AU.AFI",
        "AU.SOL",
    ];

    let mut history_map = std::collections::HashMap::new();
    let base_ts = 1767225600; // Jan 1, 2026

    for sym in &candidate_tickers {
        let clean = tr_core::clean_ticker(sym);
        let mut bars = Vec::new();
        let mut px = match clean.as_str() {
            "CSL" => 310.0,
            "MQG" => 225.0,
            "WBC" => 33.0,
            "CBA" => 169.0,
            "ANZ" => 31.0,
            "BHP" => 42.0,
            "RIO" => 125.0,
            "VAS" => 102.0,
            "IVV" => 60.0,
            "QUAL" => 55.0,
            "AFI" => 7.5,
            "SOL" => 35.0,
            _ => 50.0,
        };

        let is_culled_basket = matches!(clean.as_str(), "BHP" | "RIO");
        for i in 0..240 {
            let change = if is_culled_basket {
                if (i % 6) < 2 {
                    0.60
                } else if (i % 6) < 5 {
                    -0.70
                } else {
                    0.20
                }
            } else {
                if (i % 6) < 3 { 0.70 } else { -0.30 }
            };
            px += change;
            bars.push(tr_core::Bar {
                ts: base_ts + i * 86400,
                open: px - 0.20,
                high: px + 0.60,
                low: px - 0.60,
                close: px + 0.10,
                volume: 50_000.0,
            });
        }
        history_map.insert(sym.to_string(), bars);
    }

    let report = bot
        .sweep_and_cull_portfolio(&candidate_tickers.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &history_map);

    println!(
        "\n========================================================================================================="
    );
    println!(
        "          AUSTRALIANSUPER MEMBERDIRECT UNIVERSE: ALPHA STRATEGY CULLING REPORT                          "
    );
    println!(
        "========================================================================================================="
    );
    println!(" 🟢 QUALIFIED INSTRUMENTS (Passed Strict >=80% Win Rate Gate & AustralianSuper MemberDirect Rules):");
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );
    println!(
        "{:<9} | {:<7} | {:<12} | {:<7} | {:<8} | {:<7}",
        "Symbol", "Bars", "Return (%)", "Trades", "WinRate", "ProfitF"
    );
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );
    for q in &report.qualified {
        println!(
            "{:<9} | {:<7} | {:>+10.2}% | {:>7} | {:>7.1}% | {:>7.2}",
            q.symbol, 120, q.total_return_pct, q.total_trades, q.win_rate, q.profit_factor
        );
    }

    println!(
        "\n---------------------------------------------------------------------------------------------------------"
    );
    println!(" 🔴 CULLED INSTRUMENTS (Failed Alpha Gate / Pruned from Active Trading):");
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );
    for (sym, reason, res) in &report.culled {
        println!("{:<9} | {:<45} | WR: {:>5.1}% | Return: {:>+6.2}%", sym, reason, res.win_rate, res.total_return_pct);
    }
    println!(
        "=========================================================================================================\n"
    );

    assert!(!report.qualified.is_empty(), "Expected high-conviction compounders to qualify");
    assert!(!report.culled.is_empty(), "Expected volatile / sub-80% WR assets to be culled");
    assert!(report.qualified.iter().any(|q| q.symbol == "AU.CSL"));
    assert!(report.qualified.iter().any(|q| q.symbol == "AU.MQG"));
    assert!(report.qualified.iter().any(|q| q.symbol == "AU.WBC"));
    assert!(report.culled.iter().any(|(s, _, _)| s == "AU.BHP"));
    assert!(report.culled.iter().any(|(s, _, _)| s == "AU.RIO"));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_jepa_vs_baseline_backtest() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root_dir = manifest_dir.parent().unwrap().to_path_buf();
    let symbols = vec!["AU.CSL", "AU.MQG", "AU.WBC"];
    let client = AsxClient::default();

    println!(
        "\n========================================================================================================="
    );
    println!("  CAUSAL BACKTEST COMPARISON: PRE-JEPA (DRBT-Grid) vs JEPA-GATED (Custom Daily 360m)");
    println!(
        "========================================================================================================="
    );

    let mut base_sum = 0.0;
    let mut jepa_sum = 0.0;
    for sym in &symbols {
        let strat = load_symbol_strategy(&root_dir, sym).unwrap();
        let bars_1h = client.fetch_hourly_history(sym, 5000).await.unwrap();
        let daily_bars = tr_core::aggregate_custom_daily(&bars_1h);
        let base =
            run_backtest(sym, 360, &daily_bars, &strat.params, tr_strategy::DEFAULT_TESTING_BALANCE, 0.95, 2.0, 0.0);

        // Causal JEPA gate at each trade's entry bar
        let mut jepa_equity = tr_strategy::DEFAULT_TESTING_BALANCE;
        let mut jepa_trades = 0usize;
        let mut jepa_wins = 0usize;
        for t in &base.trades {
            let entry_ts = t.entry_time.parse::<i64>().unwrap_or(0);
            let idx = daily_bars.iter().position(|b| b.ts >= entry_ts).unwrap_or(daily_bars.len().saturating_sub(1));
            let allow =
                tr_strategy::jepa::evaluate_jepa(&daily_bars[..=idx]).map(|j| j.direction != "BEARISH").unwrap_or(true);
            if allow {
                jepa_trades += 1;
                if t.return_pct > 0.0 {
                    jepa_wins += 1;
                }
                jepa_equity *= 1.0 + (t.return_pct / 100.0);
            }
        }
        let jepa_ret =
            ((jepa_equity - tr_strategy::DEFAULT_TESTING_BALANCE) / tr_strategy::DEFAULT_TESTING_BALANCE) * 100.0;
        let jepa_wr = if jepa_trades > 0 { (jepa_wins as f64 / jepa_trades as f64) * 100.0 } else { 0.0 };

        base_sum += base.total_return_pct;
        jepa_sum += jepa_ret;
        println!(
            "{:<7} | Pre-JEPA: {:>+7.2}% ({:>2} trades, {:>5.1}% WR) | JEPA-Gated: {:>+7.2}% ({:>2} trades, {:>5.1}% WR)",
            sym, base.total_return_pct, base.total_trades, base.win_rate, jepa_ret, jepa_trades, jepa_wr
        );
    }
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );
    println!(
        "AVERAGE | Pre-JEPA: {:>+7.2}% | JEPA-Gated: {:>+7.2}%",
        base_sum / symbols.len() as f64,
        jepa_sum / symbols.len() as f64
    );
    println!(
        "=========================================================================================================\n"
    );
}

#[tokio::test]
async fn test_phase1_surprise_sizing() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root_dir = manifest_dir.parent().unwrap().to_path_buf();
    let symbols = vec!["AU.CSL", "AU.MQG", "AU.WBC"];
    let client = AsxClient::default();

    println!(
        "\n========================================================================================================="
    );
    println!("  PHASE 1: PRE-JEPA vs SURPRISE-BASED POSITION SIZING (0.5x when surprise > P90)");
    println!(
        "========================================================================================================="
    );

    let mut base_sum = 0.0;
    let mut p1_sum = 0.0;
    for sym in &symbols {
        let strat = load_symbol_strategy(&root_dir, sym).unwrap();
        let bars_1h = client.fetch_hourly_history(sym, 5000).await.unwrap();
        let daily_bars = tr_core::aggregate_custom_daily(&bars_1h);
        let base =
            run_backtest(sym, 360, &daily_bars, &strat.params, tr_strategy::DEFAULT_TESTING_BALANCE, 0.95, 2.0, 0.0);

        let mut p1_equity = tr_strategy::DEFAULT_TESTING_BALANCE;
        let mut scaled_down = 0usize;
        for t in &base.trades {
            let entry_ts = t.entry_time.parse::<i64>().unwrap_or(0);
            let idx = daily_bars.iter().position(|b| b.ts >= entry_ts).unwrap_or(daily_bars.len().saturating_sub(1));
            let scale = tr_strategy::jepa::evaluate_jepa(&daily_bars[..=idx])
                .map(|j| if j.regime_surprise > j.surprise_p90 { 0.5 } else { 1.0 })
                .unwrap_or(1.0);
            if scale < 1.0 {
                scaled_down += 1;
            }
            p1_equity *= 1.0 + (scale * t.return_pct / 100.0);
        }
        let p1_ret =
            ((p1_equity - tr_strategy::DEFAULT_TESTING_BALANCE) / tr_strategy::DEFAULT_TESTING_BALANCE) * 100.0;
        base_sum += base.total_return_pct;
        p1_sum += p1_ret;
        println!(
            "{:<7} | Pre-JEPA: {:>+7.2}% | Phase 1: {:>+7.2}% (scaled 0.5x on {}/{} trades)",
            sym, base.total_return_pct, p1_ret, scaled_down, base.total_trades
        );
    }
    println!(
        "---------------------------------------------------------------------------------------------------------"
    );
    println!(
        "AVERAGE | Pre-JEPA: {:>+7.2}% | Phase 1: {:>+7.2}%",
        base_sum / symbols.len() as f64,
        p1_sum / symbols.len() as f64
    );
    println!(
        "=========================================================================================================\n"
    );
}

#[tokio::test]
async fn test_phase2_dynamic_trailing_tightening() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root_dir = manifest_dir.parent().unwrap().to_path_buf();
    let symbols = vec!["AU.CSL", "AU.MQG", "AU.WBC"];
    let client = AsxClient::default();

    println!(
        "\n========================================================================================================="
    );
    println!("  PHASE 2: DYNAMIC TRAILING-STOP TIGHTENING (JEPA BEARISH + conf >= 0.70 during open trade)");
    println!(
        "========================================================================================================="
    );

    for sym in &symbols {
        let strat = load_symbol_strategy(&root_dir, sym).unwrap();
        let bars_1h = client.fetch_hourly_history(sym, 5000).await.unwrap();
        let daily_bars = tr_core::aggregate_custom_daily(&bars_1h);
        let base =
            run_backtest(sym, 360, &daily_bars, &strat.params, tr_strategy::DEFAULT_TESTING_BALANCE, 0.95, 2.0, 0.0);

        let mut tightened_trades = 0usize;
        for t in &base.trades {
            let entry_ts = t.entry_time.parse::<i64>().unwrap_or(0);
            let exit_ts = t.exit_time.parse::<i64>().unwrap_or(i64::MAX);
            let mut flipped = false;
            for (idx, b) in daily_bars.iter().enumerate() {
                if b.ts >= entry_ts && b.ts <= exit_ts {
                    if let Some(j) = tr_strategy::jepa::evaluate_jepa(&daily_bars[..=idx]) {
                        if j.direction == "BEARISH" && j.confidence >= 0.70 {
                            flipped = true;
                            break;
                        }
                    }
                }
            }
            if flipped {
                tightened_trades += 1;
            }
        }
        println!(
            "{:<7} | Pre-JEPA: {:>+7.2}% ({:>2} trades) | JEPA Bearish Flip Triggered: {}/{} trades",
            sym, base.total_return_pct, base.total_trades, tightened_trades, base.total_trades
        );
    }
    println!(
        "=========================================================================================================\n"
    );
}
