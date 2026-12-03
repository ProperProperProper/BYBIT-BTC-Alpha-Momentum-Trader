# US-QFEX Alpha Momentum Trader — Function-by-Function Reference

> Complete annotated reference of all core functions, invariants, inputs, and outputs across `crates/data`, `crates/strategy`, and `app/`.

---

## 1. `tr-data` (`crates/data/src/`)

### 1.1 `qfex.rs` — QFEX REST/WebSocket Client & Execution
- `calculate_qfex_execution_fee(notional, is_maker) -> f64`: Computes `notional * 0.0005` (maker) or `notional * 0.0010` (taker).
- `to_qfex_symbol(symbol) -> String`: Normalizes any US equity ticker to `<TICKER>-USD` (e.g. `NVDA` → `NVDA-USD`).
- `from_qfex_symbol(symbol) -> String`: Strips `-USD` suffix back to equity ticker.
- `QfexCredentials::from_env() -> Option<Self>`: Reads `QFEX_PUBLIC_KEY` / `QFEX_SECRET_KEY` (or macOS Keychain fallback).
- `QfexCredentials::sign(nonce, unix_ts) -> Result<String>`: HMAC-SHA256 request signature.
- `parse_retry_after(header_val, attempt) -> Duration`: Parses HTTP `Retry-After` seconds or falls back to exponential backoff (`2^attempt`s, capped).
- `QfexClient::pace_request(&self)`: Enforces `>= 1,000ms` between QFEX HTTP requests.
- `QfexClient::send_get_with_retry(&self, url, query) -> Result<Response>`: Paced GET with automatic `429` / `503` retry + backoff.
- `QfexClient::fetch_single_stock_symbols(&self) -> Result<Vec<String>>`: Fetches active QFEX single-stock `-USD` contracts, excluding `ANT-USD` and `OMH-USD`.
- `QfexClient::fetch_1m_candles_range(&self, symbol, from_ts, to_ts) -> Result<Vec<Bar>>`: Fetches `1MIN` bars in `[from_ts, to_ts]` via `fromISO`/`toISO`, sorted and deduplicated by `ts`.
- `QfexClient::fetch_candles(&self, symbol, interval, limit) -> Result<Vec<Bar>>`: Fetches up to `1,000` bars and resamples non-native minute intervals (`M2..M9`).
- `QfexClient::fetch_hourly_history(&self, symbol, limit) -> Result<Vec<Bar>>`: Fetches `1HOUR` bars.
- `QfexClient::start_mds_stream(&self, symbols)` / `get_order_book(&self, symbol)`: Streams L2 order book snapshots over WebSocket.
- `QfexClient::fetch_last_price(&self, symbol) -> Result<f64>`: Returns latest mid/close price.
- `QfexClient::submit_zero_leverage_order(...)`: Enforces `1.0x` zero-leverage notional check before submitting.

### 1.2 `cache.rs` — SQLite `BarCache`
- `BarCache::open(path)` / `open_in_memory()`: Opens `bars.sqlite3` in WAL mode and initializes `bars`, `qfex_symbols`, and `active_universe` tables.
- `BarCache::store(&mut self, symbol, tf, bars)`: Persists bars with `ON CONFLICT (symbol, tf, ts) DO NOTHING` (immutable once stored).
- `BarCache::latest_bar_ts(&self, symbol, tf) -> Option<i64>`: Returns `MAX(ts)` for delta top-up.
- `BarCache::earliest_bar_ts(&self, symbol, tf) -> Option<i64>`: Returns `MIN(ts)` for historical backfill.
- `BarCache::bar_count(&self, symbol, tf) -> usize`: Returns `COUNT(*)` for backfill threshold (`7,200`).
- `BarCache::load(&self, symbol, tf, limit) -> Result<Vec<Bar>>`: Loads most recent `limit` bars in ascending `ts` order.
- `BarCache::save_active_universe(&mut self, symbols)` / `load_active_universe(&self)`: Persists/loads `active_universe`, excluding `ANT-USD` and `OMH-USD`.

---

## 2. `tr-strategy` (`crates/strategy/src/`)

### 2.1 `bot.rs` — Schedulers & Live Paper Execution
- `PaperTradingBot::run_discovery_scheduler(&mut self, force)`: Daily/manual QFEX universe discovery → `active_universe`.
- `PaperTradingBot::run_candle_ingestion_scheduler(&mut self)`:
  - Backfills `1,000`-bar `1m` chunks backwards from `earliest_bar_ts` until `bar_count >= 7,200`.
  - Otherwise skips symbols with `now_ts - latest_bar_ts < 3600` and fetches incremental `1m` deltas.
- `PaperTradingBot::rank_top_six_candidates(results) -> Vec<BacktestResult>`: Ranks by `(trades >= 3 && win_rate >= 80% && return > 0%)` → `win_rate` → `total_return_pct`, keeping top 6.
- `PaperTradingBot::run_backtest_scheduler(&mut self, force)`: Runs every `3,600s` after completion, loads `10,000` `1m` bars, updates `trading_system.json` (`active_symbols`), and promotes `top_six[0]` if `active_symbol` dropped out and is flat.
- `PaperTradingBot::tick(&mut self) -> Result<Option<String>>`:
  - Runs the 3 schedulers, then evaluates all 6 `active_symbols` + open positions.
  - Enforces `MAX_CONCURRENT_POSITIONS = 1`, `1.0x` zero leverage, `0.001` lot step.
  - **Entry Gate:** Vetoes `BUY` if AI stance is `SELL` or JEPA is `BEARISH` (`conf >= 55%`).
  - **Exit Gate:** Hard `STOP_LOSS`/`TRAILING_STOP` exit immediately; `TAKE_PROFIT`/`OPEN_CROSSED_GRID_DOWN` hold & arm `trailing_armed = true` if JEPA is `BULLISH` (`conf >= 60%`) or AI is `BUY` (and JEPA != `BEARISH`).

### 2.2 `optimizer.rs` — Walk-Forward & Interval Sweep
- `run_interval_sweep_with_hourly(...) -> Vec<BacktestResult>`: Sweeps `STRATEGY_INTERVALS` across E-cores; skips any interval with `eval_bars.len() < 120`.
- `evaluate_alpha_strat_qualification(...)`: Enforces `MIN_PROMOTION_TRADES = 1` evidence gate.

### 2.3 `jepa.rs` & `trading_agents.rs`
- `evaluate_jepa_with_dir(bars, dir, symbol) -> Option<JepaForecast>`: 8-D latent encoder + 10-bar DCT-II rhythm + VICReg variance floor; returns `direction` (`BULLISH`/`BEARISH`/`NEUTRAL`) and `confidence`.
- `latest_agent_decision(dir, symbol, max_age_secs)`: Reads cached ticker-isolated stance from `agent_memory.json`.
- `trigger_background_agent_if_stale(dir, symbol, ctx, cooldown_secs)`: Signal-only LLM trigger (`enable_thinking: false`, `max_tokens: 256`, LaTeX stripped).

---

## 3. `us-qfex-trader` (`app/src/`)

- `action.rs`: Shared `Action` enum (`OpenChart`, `SyncWatchlist`, `ShowStratChart`, `Command`, etc.).
- `app.rs` (`TerminalApp`): Loads `trading_system.json` top-6 into `watchlist` on startup; handles `Action::SyncWatchlist` (exact 6-symbol replacement) and `Action::ShowStratChart`.
- `app/chrome.rs`: Renders Watchlist and **Backtest Results & Winning Strats** sidebar (`symbol_promoted_stats`), mapping every interval (`M4..M59, H1, H6`) to its exact `Timeframe`.
- `strategy_view.rs` (`strategy_panel`): Syncs `snap.top_six_candidates` into `sweep_results` and emits `Action::SyncWatchlist`.
- `worker.rs` (`initial_limit`, `default_limit`): Requests `5,000` bars for all strategy timeframes.
