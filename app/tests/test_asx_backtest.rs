use std::path::PathBuf;
use tr_core::{Bar, Timeframe, catalog};
use tr_data::markets::Markets;
use tr_data::{MarketData, QfexClient, from_qfex_symbol};
use tr_strategy::{
    DEFAULT_TESTING_BALANCE, PaperTradingBot, StrategyParams, load_symbol_strategy, load_trading_system, run_backtest,
};

const WATCHLIST: &[&str] = &["MRNA-USD", "ANT-USD", "NVDA-USD", "MU-USD", "SNDK-USD", "OMH-USD", "APP-USD"];

fn synthetic_1m_bars(count: usize, start_price: f64, step_drift: f64) -> Vec<Bar> {
    let base_ts: i64 = 1_760_000_000;
    let mut bars = Vec::with_capacity(count);
    let mut price = start_price;
    for i in 0..count {
        let wave =
            ((i as f64) * 0.17).sin() * (start_price * 0.008) + ((i as f64) * 0.43).cos() * (start_price * 0.004);
        let open = price.max(1.0);
        let close = (open + step_drift + wave).max(1.0);
        let high = open.max(close) * 1.003;
        let low = (open.min(close) * 0.997).max(0.5);
        bars.push(Bar {
            ts: base_ts + (i as i64) * 60,
            open,
            high,
            low,
            close,
            volume: 1_500.0 + ((i % 13) as f64) * 250.0,
        });
        price = close;
    }
    bars
}

fn resample_minute_bars(bars: &[Bar], interval_mins: usize) -> Vec<Bar> {
    if interval_mins <= 1 {
        return bars.to_vec();
    }
    let bucket_secs = (interval_mins as i64) * 60;
    let mut out: Vec<Bar> = Vec::new();
    for bar in bars {
        let bucket = (bar.ts / bucket_secs) * bucket_secs;
        match out.last_mut() {
            Some(last) if last.ts == bucket => {
                if bar.high > last.high {
                    last.high = bar.high;
                }
                if bar.low < last.low {
                    last.low = bar.low;
                }
                last.close = bar.close;
                last.volume += bar.volume;
            }
            _ => out.push(Bar {
                ts: bucket,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
            }),
        }
    }
    out
}

#[test]
fn us_qfex_catalog_and_asx_rejection() {
    assert!(!catalog::is_asx("MRNA-USD"), "US QFEX ticker must never be classified as ASX");
    assert!(!catalog::is_asx("NVDA"), "US ticker must never be classified as ASX");
    assert!(!catalog::is_asx("CSL.AX"), "catalog::is_asx must remain disabled for US-only platform");

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let markets = Markets::new().expect("Markets::new");
    for bad in ["AU.CSL", "BHP.AX", "CBA AU Equity"] {
        let res = rt.block_on(markets.history(bad, Timeframe::M1, None, 10));
        assert!(res.is_err(), "ASX/AU security {bad} must be strictly rejected");
    }

    assert_eq!(from_qfex_symbol("MRNA-USD"), "MRNA");
    assert_eq!(from_qfex_symbol("NVDA-USD"), "NVDA");
}

#[test]
fn us_qfex_fractional_100_usd_backtest_across_intervals() {
    assert!((DEFAULT_TESTING_BALANCE - 100.0).abs() < 1e-9);

    let bars_1m = synthetic_1m_bars(900, 250.0, 0.12);
    let params = StrategyParams::default();

    let mut total_trades_observed = 0usize;
    for interval in 1_usize..=9_usize {
        let bars = resample_minute_bars(&bars_1m, interval);
        assert!(!bars.is_empty(), "resampled {interval}m bars should not be empty");
        let result = run_backtest("MRNA-USD", interval, &bars, &params, DEFAULT_TESTING_BALANCE, 0.95, 2.0, 0.0);
        assert!(
            result.ending_equity.is_finite() && result.ending_equity > 0.0,
            "{interval}m backtest equity must stay finite and positive, got {}",
            result.ending_equity
        );
        let mut equity = DEFAULT_TESTING_BALANCE;
        for trade in &result.trades {
            total_trades_observed += 1;
            assert!(
                trade.qty > 0.0 && trade.qty < 1.0,
                "high-priced US stock on $100 USD must use fractional QFEX lot sizing (got qty={})",
                trade.qty
            );
            assert!(
                ((trade.qty * 1000.0).round() - trade.qty * 1000.0).abs() < 1e-6,
                "QFEX lot step must be 0.001 (got qty={})",
                trade.qty
            );
            assert!(
                trade.qty * trade.entry_price <= equity + 1e-6,
                "zero-leverage backtest must not exceed available cash equity (notional={}, equity={})",
                trade.qty * trade.entry_price,
                equity
            );
            equity += trade.net_pnl;
        }
    }
    assert!(total_trades_observed > 0, "fractional $100 USD backtest should execute at least one trade across 1m..=9m");
}

#[test]
fn us_qfex_paper_bot_loads_watchlist_and_runs_optimization() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root").to_path_buf();
    let strategies_root = workspace_root.join("strategies");

    for symbol in WATCHLIST {
        let loaded = load_symbol_strategy(&strategies_root, symbol)
            .unwrap_or_else(|e| panic!("missing strategy config for {symbol}: {e}"));
        assert!(
            (1..=9).contains(&loaded.interval),
            "strategy interval for {symbol} must be in 1m..=9m, got {}",
            loaded.interval
        );
    }

    let sys = load_trading_system(&workspace_root).expect("load trading_system.json");
    assert_eq!(sys.market, "QFEX");
    assert_eq!(sys.minute_intervals, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    for sym in WATCHLIST {
        assert!(sys.active_symbols.iter().any(|s| s == sym), "missing watchlist symbol {sym} in trading_system.json");
    }

    let tmp = std::env::temp_dir().join(format!(
        "us_qfex_bot_test_{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1)
    ));
    let _ = std::fs::create_dir_all(&tmp);

    let mut bot = PaperTradingBot::new(tmp.clone());
    assert!(
        (bot.paper_balance - DEFAULT_TESTING_BALANCE).abs() < 1e-9,
        "paper bot must start with $100 USD balance, got {}",
        bot.paper_balance
    );
    assert!(
        (bot.total_super_balance - DEFAULT_TESTING_BALANCE).abs() < 1e-9,
        "paper bot total_super_balance must start at $100 USD, got {}",
        bot.total_super_balance
    );
    assert!(
        (1..=9).contains(&bot.active_interval),
        "bot active_interval must be in 1m..=9m, got {}",
        bot.active_interval
    );

    let bars_1m = synthetic_1m_bars(400, 253.0, 0.08);
    let bt = bot.run_backtest("MRNA-USD", &bars_1m, &StrategyParams::default());
    assert_eq!(bt.symbol, "MRNA-USD");
    assert!(bt.ending_equity.is_finite() && bt.ending_equity > 0.0);

    let (opt_params, opt_res) =
        bot.run_optimization("MRNA-USD", &bars_1m, 24).expect("run_optimization should succeed");
    assert!((1..=9).contains(&opt_res.interval));
    assert!(opt_params.grid_lookback >= 5);

    let _client = QfexClient::new();
    let _ = std::fs::remove_dir_all(&tmp);
}
