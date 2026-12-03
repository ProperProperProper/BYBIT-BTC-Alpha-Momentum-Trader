# Investment Thesis: US-QFEX Alpha Momentum Portfolio (Strict >= 80% Win Rate Gate)

**Portfolio Architecture:** US-QFEX 24x7 Zero-Leverage Alpha Momentum Portfolio  
**Watchlist Symbols:** `MRNA-USD`, `ANT-USD`, `NVDA-USD`, `MU-USD`, `SNDK-USD`, `OMH-USD`, `APP-USD`  
**Capital Model:** `$100.00 USD` starting balance, strict `1.0x` zero leverage, `0.10%` taker / `0.05%` maker QFEX fee model.

Every watchlist instrument is evaluated continuously across `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 360m` candlesticks aggregated from canonical QFEX `1m` data and stored in `bars.sqlite3`, using causal candle-close signal evaluation and intrabar risk tracking (`SL`, `TP`, and trailing stops), with persisted results stored per symbol in `strategies/<SLUG>/backtest_stats.json`.
