# Watchlist Selection & Qualification: US-QFEX Alpha Momentum Portfolio

**Universe:** Pure US equities & QFEX perpetual contracts (`MRNA-USD`, `ANT-USD`, `NVDA-USD`, `MU-USD`, `SNDK-USD`, `OMH-USD`, `APP-USD`).

All 7 watchlist instruments remain active in `trading_system.json` for 24x7 market monitoring, SQLite candle caching, and periodic sweeps of `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 360m` candles aggregated from QFEX `1m` data. Strategies meeting the `>= 80.0%` win-rate, `>= 3` trades, positive net return, and `>= 1.5` profit-factor criteria are promoted to `strategies/<SLUG>/paper.json`, while all multi-trade sweep outcomes persist to `strategies/<SLUG>/backtest_stats.json`.
