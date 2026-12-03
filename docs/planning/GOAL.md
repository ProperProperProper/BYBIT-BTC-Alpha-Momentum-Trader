# Goal: US-QFEX-Alpha-Momentum-Trader

An automated, strategy-driven, and quantitative trading platform and autonomous execution engine in pure Rust for 24x7 US Equity & QFEX perpetual stock contracts (`MRNA-USD`, `ANT-USD`, `NVDA-USD`, `MU-USD`, `SNDK-USD`, `OMH-USD`, `APP-USD`).

Combines native GPU charting (`wgpu`/Metal) with automated algorithmic trading (DRBT-Grid), JEPA delayed-generalization scoring, AI-assisted hyperparameter optimization over `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 360m` candles aggregated from canonical QFEX `1m` data, single-position-per-symbol portfolio constraints, strict zero leverage (`1.0x`), QFEX fee schedules (`0.10%` taker / `0.05%` maker), and Apple Silicon thermal management. Starting balance is **$100.00 USD** (`100%` USD denominated).

## Portfolio Architecture (`>= 80%` Win Rate Qualification Gate)
See [`docs/analysis/US_QFEX_ALPHA_MOMENTUM_THESIS.md`](../analysis/US_QFEX_ALPHA_MOMENTUM_THESIS.md) and [`docs/planning/us_qfex_alpha_stock_selection_rationale.md`](us_qfex_alpha_stock_selection_rationale.md):
- **Active Watchlist (All 7 Tracked 24x7)**: `MRNA-USD`, `ANT-USD`, `NVDA-USD`, `MU-USD`, `SNDK-USD`, `OMH-USD`, `APP-USD`.
- **Execution Rules**: Zero leverage (`1.0x`), strictly max `1` open position per symbol, candle-close signal execution with causal next-bar/intrabar risk exits, and parameter sweeps across the nine configured aggregate intervals persisted per symbol in `backtest_stats.json`.

## Security Hardening Mandates
1. **Isolated & Dedicated Candle Feeds**: Routes US-equity and QFEX perpetual candles strictly through `QfexClient` (`wss://mds.qfex.com` + QFEX REST), with no Yahoo candle fallback, and SQLite persistence (`bars.sqlite3`).
2. **Watchlist-Focused Execution**: Only pure US/QFEX tickers run live paper trading and backtesting.
3. **Loopback-Only Validator**: Non-loopback restricted services and legacy non-US tickers are blocked.
4. **No Email / Webhooks**: Zero outgoing email dispatching or webhooks; notifications render locally in-app.
5. **No SSH / FTP**: Remote administration and file transfer protocols are strictly forbidden.
6. **No Auto-Updater / Telemetry**: Sparkle and remote update checkers are permanently removed.
7. **No Secrets in Repo**: Local keychain / environment configuration; zero credentials committed.

## Architecture
- **Pure Rust Stack**: Native `wgpu` GPU rendering, `egui` UI, `tokio` async engine, `rusqlite` bar cache (`bars.sqlite3`).
- **Data Crate (`crates/data`)**: Implements `QfexClient` (`crates/data/src/qfex.rs`), `Markets`, and `PaperFunds`/`PaperPosition`/`PaperOrder` (`crates/data/src/paper.rs`).
- **Strategy & JEPA Engine (`crates/strategy`)**: Quantitative backtesting across `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 360m`, `512`-candidate multi-interval optimization, L2-regularized JEPA forecasting, cooling governor, and autonomous paper trading bot.
- **Desktop Bundle**: `us-qfex-trader` packaged as `/Applications/US-QFEX Alpha Momentum Trader.app`.
