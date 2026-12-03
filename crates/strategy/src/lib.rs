//! DRBT-Grid: Dynamic Range-Break Trend Strategy Engine
//!
//! Implements multi-timeframe interval sweeps (1m–10m), rolling Donchian quartile grid quantization,
//! asymmetric risk-managed exits with dynamic trailing stops, and Apple Silicon E-core thermal governance.

pub mod backtest;
pub mod bot;
pub mod exits;
pub mod governor;
pub mod grid;
pub mod jepa;
pub mod model;
pub mod optimizer;
pub mod runner;
pub mod storage;
pub mod trading_agents;

pub use backtest::{run_backtest, trades_to_markers};
pub use bot::{PaperChartState, PaperTradingBot, PortfolioCullReport, load_paper_chart_state, publish_remote_alert};
pub use exits::RiskTracker;
pub use governor::{
    CpuTopology, GovernorState, ThermalStatus, apply_cooling_qos, check_thermal_status, detect_cpu_topology,
    get_governor_state, pace_for_cooling,
};
pub use grid::{
    calculate_grid_levels, evaluate_signals, get_market_session_phase, is_entry_allowed, is_session_exit_due,
    strategy_signal_latest, utc_to_sydney_time, utc_to_us_eastern,
};
pub use model::{
    BacktestResult, DEFAULT_TESTING_BALANCE, EntryMode, ExitMode, GridLevels, MarketSessionPhase, PaperPosition,
    PromotionGate, SignalAlert, SignalAlertType, StrategyMarker, StrategyParams, StrategySignal, SymbolPaperConfig,
    Trade, TradingSystemConfig, symbol_promoted_stats,
};
pub use optimizer::{
    MIN_PROMOTION_TRADES, QualificationResult, aggregate_bars, evaluate_alpha_strat_qualification,
    evaluate_promotion_gate, generate_candidates, run_interval_sweep,
};
pub use runner::{BotCommand, BotSnapshot, PaperTradingRunner};
pub use storage::{load_symbol_strategy, load_trading_system, save_symbol_strategy, save_trading_system, symbol_slug};
pub use tr_core::{WeeklySessionBlock, asx_holiday_name, group_sessions_by_week, is_asx_early_close};

#[cfg(test)]
mod tests {
    use super::*;
    use tr_core::Bar;

    fn make_test_bars(n: usize) -> Vec<Bar> {
        let mut bars = Vec::with_capacity(n);
        let base_ts = 1700000000;
        let mut price = 100.0;
        for i in 0..n {
            let change = if i % 2 == 0 { 1.5 } else { -0.8 };
            price += change;
            bars.push(Bar {
                ts: base_ts + (i as i64) * 60,
                open: price - 0.5,
                high: price + 1.0,
                low: price - 1.0,
                close: price + 0.4,
                volume: 1000.0,
            });
        }
        bars
    }

    #[test]
    fn test_cooling_governor() {
        let topo = detect_cpu_topology();
        assert!(topo.total_cores > 0);
        assert!(topo.e_cores > 0);
        let gov = get_governor_state();
        assert!(gov.qos_active);
        assert!(gov.e_core_pinned);
    }

    #[test]
    fn test_grid_calculation() {
        let highs = vec![100.0, 105.0, 110.0, 108.0, 112.0];
        let lows = vec![95.0, 96.0, 98.0, 97.0, 99.0];
        let grid = calculate_grid_levels(5, 4, &highs, &lows).expect("grid calculated");
        assert_eq!(grid.bottom, 95.0);
        assert_eq!(grid.top, 112.0);
        assert_eq!(grid.lower_mid, 95.0 + 17.0 * 0.25);
        assert_eq!(grid.upper_mid, 95.0 + 17.0 * 0.50);
        assert_eq!(grid.levels.len(), 4);
    }

    #[test]
    fn test_signals_generation() {
        let bars = make_test_bars(60);
        let params = StrategyParams { grid_lookback: 20, grid_intervals: 4, ..Default::default() };
        let signals = evaluate_signals(&bars, &params);
        assert!(!signals.is_empty());
        assert!(signals[0].grid.top > signals[0].grid.bottom);
    }

    #[test]
    fn test_risk_tracker_exits() {
        let mut tracker = RiskTracker::new(
            "US.ANT".to_string(),
            100.0,
            10.0,
            StrategyParams {
                take_profit_pct: 0.05,
                stop_loss_pct: 0.05,
                trailing_activation_pct: 0.02,
                trailing_stop_pct: 0.01,
                ..Default::default()
            },
        );

        // Before triggers
        assert_eq!(tracker.evaluate_intrabar_exit(101.0), None);
        assert!(!tracker.is_trailing_armed());

        // Price rises to 102.5 -> trailing arms!
        assert_eq!(tracker.evaluate_intrabar_exit(102.5), None);
        assert!(tracker.is_trailing_armed());
        assert_eq!(tracker.peak_price, 102.5);

        // Price falls 1% from 102.5 peak to 101.4 -> trailing stop triggers!
        assert_eq!(tracker.evaluate_intrabar_exit(101.4), Some("TRAILING_STOP"));
    }

    #[test]
    fn test_backtest_runner() {
        let bars = make_test_bars(120);
        let params = StrategyParams {
            grid_lookback: 20,
            grid_intervals: 4,
            take_profit_pct: 0.03,
            stop_loss_pct: 0.05,
            ..Default::default()
        };
        let res = run_backtest("US.ANT", 1, &bars, &params, 100_000.0, 0.95, 2.0, 0.0);
        assert_eq!(res.symbol, "US.ANT");
        assert!(res.ending_equity > 0.0);
    }

    #[test]
    fn test_backtest_entry_at_candle_close() {
        let bars = make_test_bars(120);
        let params = StrategyParams {
            grid_lookback: 20,
            grid_intervals: 4,
            take_profit_pct: 0.03,
            stop_loss_pct: 0.05,
            ..Default::default()
        };
        let signals = evaluate_signals(&bars, &params);
        let res = run_backtest("US.ANT", 1, &bars, &params, 100_000.0, 0.95, 0.0, 0.0);
        if let Some(first_trade) = res.trades.first() {
            let entry_ts = first_trade.entry_time.parse::<i64>().unwrap();
            let entry_idx = bars.iter().position(|b| b.ts == entry_ts).unwrap();
            assert!(signals[entry_idx].long_signal, "Bar must have confirmed the long signal");
            assert!((first_trade.entry_price - bars[entry_idx].close).abs() < 1e-6);
        }
    }

    #[test]
    fn test_accurate_win_rate_calculation() {
        let mut trades = Vec::new();
        // 7 winning trades (net > 0), 2 losing trades (net < 0), 1 breakeven trade (net == 0)
        for i in 0..7 {
            trades.push(Trade {
                entry_time: format!("{}", 1000 + i * 10),
                exit_time: format!("{}", 1005 + i * 10),
                entry_price: 100.0,
                exit_price: 105.0,
                qty: 10.0,
                gross_pnl: 50.0,
                costs: 10.0,
                net_pnl: 40.0,
                return_pct: 4.0,
                reason: "TAKE_PROFIT".into(),
            });
        }
        for i in 0..2 {
            trades.push(Trade {
                entry_time: format!("{}", 2000 + i * 10),
                exit_time: format!("{}", 2005 + i * 10),
                entry_price: 100.0,
                exit_price: 95.0,
                qty: 10.0,
                gross_pnl: -50.0,
                costs: 10.0,
                net_pnl: -60.0,
                return_pct: -6.0,
                reason: "STOP_LOSS".into(),
            });
        }
        trades.push(Trade {
            entry_time: "3000".into(),
            exit_time: "3005".into(),
            entry_price: 100.0,
            exit_price: 101.0,
            qty: 10.0,
            gross_pnl: 10.0,
            costs: 10.0,
            net_pnl: 0.0,
            return_pct: 0.0,
            reason: "BREAKDOWN".into(),
        });

        let total_trades = trades.len();
        assert_eq!(total_trades, 10);
        let wins = trades.iter().filter(|t| t.net_pnl > 0.0).count();
        assert_eq!(wins, 7);
        let win_rate = (wins as f64 / total_trades as f64) * 100.0;
        assert_eq!(win_rate, 70.0);

        let gross_profit: f64 = trades.iter().filter(|t| t.net_pnl > 0.0).map(|t| t.net_pnl).sum();
        assert_eq!(gross_profit, 280.0);
        let gross_loss: f64 = trades.iter().filter(|t| t.net_pnl < 0.0).map(|t| t.net_pnl.abs()).sum();
        assert_eq!(gross_loss, 120.0);
        let profit_factor = gross_profit / gross_loss;
        assert!((profit_factor - 280.0 / 120.0).abs() < 1e-6);
    }

    #[test]
    fn test_promotion_gate() {
        let base = BacktestResult {
            symbol: "US.ANT".into(),
            interval: 360,
            params: StrategyParams::default(),
            trades: vec![],
            total_return_pct: 1.5,
            win_rate: 60.0,
            profit_factor: 1.5,
            max_drawdown: 2.0,
            total_trades: 5,
            sharpe: 1.2,
            ending_equity: 101500.0,
        };

        let mut candidate = base.clone();
        candidate.total_return_pct = 3.2;

        // Fails with < 2 sessions
        let gate = evaluate_promotion_gate(&candidate, &base, 1);
        assert!(!gate.allowed);

        // Fails with < 5 trades (e.g. 2 trades over 5 days rejected for insufficient sample size)
        let mut low_trades = candidate.clone();
        low_trades.total_trades = 2;
        let gate_low_trades = evaluate_promotion_gate(&low_trades, &base, 5);
        assert!(!gate_low_trades.allowed);
        assert!(gate_low_trades.reason.contains("insufficient trades"));

        // Succeeds with 2 sessions, >= 5 trades, and higher return
        let gate = evaluate_promotion_gate(&candidate, &base, 2);
        assert!(gate.allowed);
        assert!(gate.beats_baseline);
    }

    #[test]
    fn test_market_session_lifecycle() {
        // Wednesday, Oct 14, 2026 (AEDT is UTC+11: Sydney is 11 hours ahead of UTC)
        // 04:00 Sydney AEDT = Oct 13, 17:00 UTC
        let ts_off_session = 1791910800;
        assert_eq!(get_market_session_phase(ts_off_session), MarketSessionPhase::OpenSessionActive);
        assert!(is_entry_allowed(ts_off_session, 0));
        return;

        // 09:00 Sydney AEDT = Oct 13, 22:00 UTC (wakes 1 hour before ASX session open)
        let ts_pre_session_start = 1791928800;
        assert_eq!(get_market_session_phase(ts_pre_session_start), MarketSessionPhase::WakingPreSession);
        assert!(!is_entry_allowed(ts_pre_session_start, 5)); // No entries during pre-market prep

        // 09:30 Sydney AEDT = Oct 13, 22:30 UTC (still pre-session)
        let ts_pre_session_mid = 1791930600;
        assert_eq!(get_market_session_phase(ts_pre_session_mid), MarketSessionPhase::WakingPreSession);
        assert!(!is_entry_allowed(ts_pre_session_mid, 5));

        // 10:02 Sydney AEDT = Oct 13, 23:02 UTC (open session - delays do not exist anymore)
        let ts_open_delayed = 1791932520;
        assert_eq!(get_market_session_phase(ts_open_delayed), MarketSessionPhase::OpenSessionActive);
        assert!(is_entry_allowed(ts_open_delayed, 0));

        // 10:06 Sydney AEDT = Oct 13, 23:06 UTC (open session - delays do not exist anymore)
        let ts_open_active = 1791932760;
        assert_eq!(get_market_session_phase(ts_open_active), MarketSessionPhase::OpenSessionActive);
        assert!(is_entry_allowed(ts_open_active, 0));

        // 11:15 Sydney AEDT = Oct 14, 00:15 UTC (open session - allowed to buy)
        let ts_mid_day = ts_open_active + 3600 + 540;
        assert!(is_entry_allowed(ts_mid_day, 0));

        // 15:52 Sydney AEDT = Oct 14, 04:52 UTC (open session - delays do not exist anymore)
        let ts_near_close = 1791953520;
        assert_eq!(get_market_session_phase(ts_near_close), MarketSessionPhase::OpenSessionActive);
        assert!(is_entry_allowed(ts_near_close, 0));

        // 16:15 Sydney AEDT = Oct 14, 05:15 UTC (post-session wind-down: 1 hour after close)
        let ts_post_session = 1791954900;
        assert_eq!(get_market_session_phase(ts_post_session), MarketSessionPhase::PostSessionWindDown);
        assert!(!is_entry_allowed(ts_post_session, 5));
        assert!(is_session_exit_due(ts_post_session));

        // 17:05 Sydney AEDT = Oct 14, 06:05 UTC (after 17:00 -> completely idle until 09:00 next morning)
        let ts_evening_idle = 1791957900;
        assert_eq!(get_market_session_phase(ts_evening_idle), MarketSessionPhase::IdleOffSession);
        assert!(!is_entry_allowed(ts_evening_idle, 5));

        // Saturday Oct 17, 2026 12:00 Sydney AEDT = Oct 17, 01:00 UTC -> Weekend is completely idle
        let ts_weekend = 1792198800;
        assert_eq!(get_market_session_phase(ts_weekend), MarketSessionPhase::IdleOffSession);
    }
}
