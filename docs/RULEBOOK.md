# US-QFEX Alpha Momentum Trader — System Rule Book

This document defines the **hard rules** governing market data, storage, backtesting, live paper trading, and JEPA/AI execution in `US-QFEX-Alpha-Momentum-Trader`.

---

## 1. Market & Universe Rules (`crates/data`)

- **Pure QFEX 24×7 US Equities:** All equity market data, quotes, and candles come exclusively from QFEX (`https://api.qfex.com`, `-USD` suffix). Zero Yahoo Finance equity fallback.
- **Permanent Exclusions:** `ANT-USD` and `OMH-USD` are permanently excluded from discovery, ingestion, backtesting, watchlists, and trading.
- **Rate Limiting & Pacing:**
  - Minimum `1s` pacing between QFEX HTTP requests (`pace_request`).
  - Automatic `429 Too Many Requests` handling using `Retry-After` header + exponential backoff (`send_get_with_retry`).
- **Universe Persistence:** Active QFEX symbols are persisted in `bars.sqlite3` (`active_universe` table) via `save_active_universe` / `load_active_universe`.

---

## 2. Data & Storage Rules (`crates/data/src/cache.rs`, `crates/strategy/src/bot.rs`)

- **Canonical `1m` Feed:** All strategy intervals are aggregated from canonical `1m` bars stored in `bars.sqlite3`.
- **Immutable Candles:** Once a candle `(symbol, tf, ts)` is stored in `bars.sqlite3`, it is **never modified or overwritten** (`ON CONFLICT (symbol, tf, ts) DO NOTHING`).
- **Backfill & Delta Ingestion (`run_candle_ingestion_scheduler`):**
  - **Backfill:** Any symbol with `< 7,200` `1m` bars (~5 days, enough for `120+` bars on every interval up to `1h`) backfills `1,000`-bar chunks backwards via QFEX `fromISO` / `toISO` using `earliest_bar_ts` (`MIN(ts)`).
  - **Delta Top-Up:** Once a symbol has `7,200+` `1m` bars, it skips updates if `latest_bar_ts` is `< 3,600s` (1 hour) old, and otherwise fetches only the missing delta since `latest_bar_ts`.

---

## 3. Strategy & Walk-Forward Backtest Rules (`crates/strategy`)

- **Strategy:** Pure **DRBT-Grid Open-Cross** across `STRATEGY_INTERVALS`: `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 1h (60)`.
- **Parameter Search Space:**
  - `grid_intervals`: `2..=20`
  - `grid_lookback`: `5..=120`
  - `stop_loss_pct`, `take_profit_pct`, `trailing_activation_pct`, `trailing_stop_pct`: `0.2%` step grid.
- **Hard Walk-Forward Minimum:** An interval **must** have `>= 120` aggregated bars (`eval_bars.len() >= 120`) to be eligible for walk-forward optimization.
- **Hard Evidence Gate:** `MIN_PROMOTION_TRADES = 1`.
- **Top-6 Ranking (`rank_top_six_candidates`):**
  - Qualifies candidates with `total_trades >= 3`, `win_rate >= 80.0%`, and `total_return_pct > 0.0%`, sorted by win rate then return %, retaining the **top 6**.
  - Updates `trading_system.json` (`active_symbols`), GUI Watchlist (`SyncWatchlist` — exact 6-symbol replacement), and Strategy Lab `sweep_results`.
- **Backtest Cadence:** `run_backtest_scheduler` runs every `60` minutes after the previous cycle completes, loading up to `10,000` `1m` bars per symbol from `bars.sqlite3`.

---

## 4. Live Paper Trading Rules (`crates/strategy/src/bot.rs`)

- **Account & Sizing:** `$100.00` USD starting balance, strict **`1.0x` zero leverage**, `0.001` fractional lot step, QFEX fee model (`0.10%` taker / `0.05%` maker).
- **Multi-Symbol Evaluation, Single Position:**
  - `tick()` evaluates all **6** `active_symbols` from `trading_system.json` (plus any symbol with an open position).
  - **`MAX_CONCURRENT_POSITIONS = 1`** across the entire account.
- **Symbol Rotation:**
  - If `active_symbol` drops out of the new top 6 and is flat, it automatically switches to `top_six[0]` (with its promoted interval and params).
  - If a removed symbol still has an open position, the bot manages it until exit, then stops trading it.

---

## 5. JEPA & AI Rules (`crates/strategy/src/jepa.rs`, `trading_agents.rs`, `bot.rs`)

- **Self-Supervised JEPA:** 8-D latent market-state predictor using log returns and 10-bar DCT-II frequency rhythm, elastic identity regularization, VICReg-style variance floor, persisted to `jepa_weights.json`.
- **Signal-Only Triggering:** JEPA and AI agents are **never** triggered by universe fetches, candle ingestion, or backtest sweeps—only when a live `BUY` or `EXIT` signal fires (or manually in Strategy Lab).
- **Entry Gate:**
  - Vetoes `BUY` if cached AI stance is `SELL` or if JEPA predicts `BEARISH` with `>= 55%` confidence.
- **Exit Gate:**
  - On `TAKE_PROFIT` or `OPEN_CROSSED_GRID_DOWN`, evaluates JEPA + AI and **holds to extend profit take** if JEPA is `BULLISH` (`>= 60%` confidence) or AI stance is `BUY` (and JEPA is not `BEARISH`), immediately arming `trailing_armed = true` and updating `peak_price`.
  - Hard `STOP_LOSS` and `TRAILING_STOP` exits are **never** overridden.
- **LLM Hygiene:** `chat_template_kwargs: { "enable_thinking": false }`, `max_tokens: 256`, ticker-isolated `agent_memory.json`, LaTeX formatting stripped.
