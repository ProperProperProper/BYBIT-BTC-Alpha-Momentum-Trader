# Chapter 1: `tr-core` & `tr-data` — Domain Primitives, QFEX Client, and Immutable Storage

## 1. `tr-core` (`crates/core/src/`)

### 1.1 `bar.rs` — OHLCV & Session Primitives
- **`pub struct Bar`**: `{ pub ts: i64, pub open: f64, pub high: f64, pub low: f64, pub close: f64, pub volume: f64 }`.
  - `ts` is Unix epoch seconds (UTC). All strategy and chart pipelines sort ascending by `ts` and deduplicate by `ts`.
- **`pub struct Series`**: `{ pub symbol: String, pub tf: Timeframe, pub bars: Vec<Bar> }`.
- **Session Helpers:** `utc_to_sydney_time(ts)`, `is_session_trading_day(date)`, `prev_session_trading_day(date)`, `is_session_holiday(date)`, `session_holiday_name(date)`, `is_session_early_close(date)`, `group_sessions_by_week(bars)`, `group_candles_by_date(bars)`, `aggregate_custom_daily(bars)`.

### 1.2 `timeframe.rs` — Canonical & Strategy Timeframes
- **`pub enum Timeframe`**: `M1, M2, M3, M4, M5, M6, M7, M8, M9, M14, M19, M29, M44, M59, H1, H6, CustomDaily`.
- **`Timeframe::ALL`**: `[M1, M4, M7, M9, M14, M19, M29, M44, M59, H1]` — canonical `1m` feed plus the 9 strategy aggregate intervals.
- **`Timeframe::resample(&self, bars_1m: &[Bar]) -> Vec<Bar>`**: Aggregates `1m` bars into bucketed OHLCV bars (`ts` aligned to interval boundary).

### 1.3 `security.rs` & `catalog.rs`
- **`pub enum AssetClass`**: `Equity, Etf, Crypto, Forex, Index, Commodity, Bond, Perp`.
- **`pub struct Security`**: `{ ticker, name, class, yellow_key, ... }` with `key()` normalization.
- **`looks_like_ticker(s: &str) -> bool`** & **`is_fiat(code: &str) -> bool`**.

---

## 2. `tr-data` (`crates/data/src/`)

### 2.1 `qfex.rs` — QFEX 24×7 US-Equity Perpetuals Client
- **Constants:**
  - `QFEX_INITIAL_CANDLE_LIMIT: usize = 1000` (per-request API cap).
  - `QFEX_STOCK_TAKER_FEE_RATE: f64 = 0.0010` (10 bps).
  - `QFEX_STOCK_MAKER_FEE_RATE: f64 = 0.0005` (5 bps).
- **Symbol Normalization:**
  - `pub fn to_qfex_symbol(symbol: &str) -> String`: Normalizes equity tickers to `<TICKER>-USD`.
  - `pub fn from_qfex_symbol(symbol: &str) -> String`: Strips `-USD`.
- **Authentication & Signing:**
  - `QfexCredentials::from_env() -> Option<Self>`: Reads `QFEX_PUBLIC_KEY` / `QFEX_SECRET_KEY` (with macOS Keychain fallback).
  - `QfexCredentials::sign(&self, nonce: &str, unix_ts: u64) -> Result<String>`: HMAC-SHA256 signature.
- **Rate Limiting & Retry:**
  - `pub fn parse_retry_after(header_val: Option<&str>, attempt: u32) -> Duration`: Parses `Retry-After` seconds or computes exponential backoff (`2^attempt`s).
  - `QfexClient::pace_request(&self)`: Enforces `>= 1,000ms` between HTTP requests.
  - `QfexClient::send_get_with_retry(&self, url: &str, query: &[(&str, &str)]) -> Result<reqwest::Response>`: Paced GET with automatic `429` / `503` retry.
- **Market Data & Execution:**
  - `fetch_single_stock_symbols(&self) -> Result<Vec<String>>`: Discovers active QFEX `-USD` single-stock contracts, permanently excluding `ANT-USD` and `OMH-USD`.
  - `fetch_1m_candles_range(&self, symbol: &str, from_ts: i64, to_ts: i64) -> Result<Vec<Bar>>`: Fetches `1MIN` bars in `[from_ts, to_ts]` via `fromISO`/`toISO`, sorted & deduplicated by `ts`.
  - `fetch_candles(&self, symbol: &str, interval: &str, limit: usize) -> Result<Vec<Bar>>`: Fetches up to `1,000` bars and resamples `M2..M9`.
  - `fetch_hourly_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>>`: Fetches `1HOUR` bars.
  - `start_mds_stream(&self, symbols: Vec<String>)` / `get_order_book(&self, symbol: &str) -> Option<QfexBookSnapshot>`: WebSocket L2 order book stream.
  - `fetch_last_price(&self, symbol: &str) -> Result<f64>`: Latest mid/close price.
  - `submit_zero_leverage_order(...)`: Enforces `1.0x` zero-leverage notional check.

### 2.2 `cache.rs` — Immutable SQLite `BarCache`
- **Database:** `~/Library/Application Support/us-qfex-trader/bars.sqlite3` (`PRAGMA journal_mode = WAL`).
- **Tables:**
  - `bars (symbol TEXT, tf TEXT, ts INTEGER, o REAL, h REAL, l REAL, c REAL, v REAL, PRIMARY KEY (symbol, tf, ts)) WITHOUT ROWID`
  - `qfex_symbols (symbol TEXT PRIMARY KEY, status TEXT, fetched_at INTEGER)`
  - `active_universe (symbol TEXT PRIMARY KEY, updated_ts INTEGER)`
- **Methods:**
  - `open(path)` / `open_in_memory()`
  - `store(&mut self, symbol: &str, tf: Timeframe, bars: &[Bar]) -> Result<()>`: Uses `ON CONFLICT (symbol, tf, ts) DO UPDATE SET ... WHERE bars.ts >= (strftime('%s', 'now') - 120)` — **what:** allows the currently-forming live bar (`< 120s` old) to update its close/high/low/volume, **why:** ensures live `1m` bars reflect their final close without ever mutating closed historical bars.
  - `latest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64>`: `MAX(ts)` for delta top-up.
  - `earliest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64>`: `MIN(ts)` for historical backfill.
  - `bar_count(&self, symbol: &str, tf: Timeframe) -> usize`: `COUNT(*)` for `7,200`-bar backfill threshold.
  - `load(&self, symbol: &str, tf: Timeframe, limit: usize) -> Result<Vec<Bar>>`: Loads most recent `limit` bars ascending by `ts`.
  - `save_active_universe(&mut self, symbols: &[String])` / `load_active_universe(&self) -> Result<Vec<String>>`: Persists/loads `active_universe`, filtering out `ANT-USD` and `OMH-USD`.
# Chapter 2: `tr-strategy` — DRBT-Grid, Walk-Forward Optimizer, Paper Bot & JEPA/AI

## 1. Core Strategy & Risk (`model.rs`, `signals.rs`, `risk.rs`)

### 1.1 `StrategyParams` (`model.rs`)
- `grid_lookback: usize` (`5..=120`) — Donchian high/low window.
- `grid_intervals: usize` (`2..=20`) — Number of quartile grid levels.
- `entry_mode: EntryMode` (`LowerHalfCross`, `AnyGridCross`, etc.).
- `exit_mode: ExitMode` (`TopBreakdown`, `AnyGridCrossDown`, etc.).
- `stop_loss_pct: f64`, `take_profit_pct: f64`, `trailing_activation_pct: f64`, `trailing_stop_pct: f64` (`0.2%` step grid).

### 1.2 `STRATEGY_INTERVALS` & `MIN_PROMOTION_TRADES` (`lib.rs`)
- `STRATEGY_INTERVALS: [usize; 9] = [4, 7, 9, 14, 19, 29, 44, 59, 60]` (`4m..1h`).
- `MIN_PROMOTION_TRADES: usize = 1` (hard rule).

### 1.3 `RiskTracker` (`risk.rs`)
- Tracks `entry_price`, `qty`, `peak_price`, and `trailing_armed`.
- `evaluate_intrabar_exit(current_price) -> Option<&'static str>`: Checks `STOP_LOSS`, `TRAILING_STOP`, and `TAKE_PROFIT`.

---

## 2. Walk-Forward Optimizer (`optimizer.rs`)

- **`run_interval_sweep_with_hourly(symbol, bars_1m, _, intervals, params, capital) -> Vec<BacktestResult>`**:
  - Distributes intervals across Apple Silicon E-cores (`apply_cooling_qos`, `pace_for_cooling`).
  - **Hard 120-Bar Minimum:** `if eval_bars.len() < 120 { continue; }` — intervals without 120 aggregated bars are ineligible.
  - Sorts results descending by `total_return_pct`.
- **`evaluate_alpha_strat_qualification(...)`**: Enforces `MIN_PROMOTION_TRADES = 1` and drawdown/win-rate qualification.

---

## 3. `PaperTradingBot` (`bot.rs`) & `BotRunner` (`runner.rs`)

### 3.1 Three Independent Schedulers (`bot.rs`)
1. **`run_discovery_scheduler(&mut self, force: bool)`:** Daily/manual QFEX active-symbol discovery, persisted to `active_universe` in `bars.sqlite3`.
2. **`run_candle_ingestion_scheduler(&mut self)`:**
   - **Backfill:** If `bar_count < 7,200` and `earliest_bar_ts` exists, fetches `1,000` `1m` bars older than `earliest_bar_ts` via `fetch_1m_candles_range`.
   - **Delta:** Otherwise skips symbols with `now_ts - latest_bar_ts < 3600` (1h) and fetches only missing `1m` bars since `latest_bar_ts`.
3. **`run_backtest_scheduler(&mut self, force: bool)`:**
   - Runs `3,600s` (60m) after `last_backtest_completed_ts`.
   - Loads `10,000` `1m` bars per symbol from `bars.sqlite3`.
   - Calls `rank_top_six_candidates(results)`: qualifies `total_trades >= 3 && win_rate >= 80.0 && total_return_pct > 0.0`, sorts by qualification → `win_rate` → `total_return_pct`, keeps **top 6**.
   - Updates `trading_system.json` (`active_symbols`). If `active_symbol` dropped out of `top_six` and is flat, promotes `top_six[0]`.

### 3.2 Live Execution (`tick()`)
- Evaluates all **6** `active_symbols` from `trading_system.json` + any open position.
- **`MAX_CONCURRENT_POSITIONS = 1`** across the entire account.
- **Sizing:** `1.0x` zero leverage, `0.001` fractional lot step, `±0.02%` slippage, QFEX fees (`0.10%` taker).
- **Entry Gate:** Vetoes `BUY` if AI stance is `SELL` or JEPA is `BEARISH` (`confidence >= 55%`).
- **Exit Gate:** Hard `STOP_LOSS`/`TRAILING_STOP` execute immediately; `TAKE_PROFIT`/`OPEN_CROSSED_GRID_DOWN` hold & arm `trailing_armed = true` + update `peak_price` if JEPA is `BULLISH` (`confidence >= 60%`) or AI is `BUY` (and JEPA != `BEARISH`).

---

## 4. JEPA & Native AI (`jepa.rs`, `trading_agents.rs`)

- **`evaluate_jepa_with_dir(bars, dir, symbol) -> Option<JepaForecast>`**:
  - 8-D latent encoder: `[log_ret, range, body, upper_wick, lower_wick, vol_ratio, dct_c1, dct_c2]`.
  - Elastic identity regularization + VICReg-style variance floor; persisted to `jepa_weights.json`.
- **`trading_agents.rs`**:
  - Signal-only triggering (`trigger_background_agent_if_stale`), `chat_template_kwargs: { "enable_thinking": false }`, `max_tokens: 256`, ticker-isolated `agent_memory.json`, LaTeX stripped.
# Chapter 3: `tr-broker`, `tr-chart`, and `tr-macos`

## 1. `tr-broker` (`crates/broker/src/`)
- **`model.rs`**: `Account`, `Position`, `Order`, `InstrumentKind` (`Stock`, `Etf`, `Option`, `Future`), `Portfolio`, `totals()`.
- **`client.rs` / `trading.rs`**: Signed broker-gateway order preview, placement, cancellation, and capability checks.
- **`secrets.rs`**: macOS Keychain & private file-store secret management (never logs secrets in `Debug`).
- **`sample.rs`**: Deterministic offline simulator for unit/integration tests.

## 2. `tr-chart` (`crates/chart/src/`)
- **`gpu.rs`**: `wgpu` instanced candlestick, volume, and line-series renderer (`SeriesGpu::build`, `ChartCallback`, `Reveal`).
- **`scene.rs`**: `ChartType` (`Candles`, `Bars`, `Line`, `Area`), `PricePane`, `Overlay`, `LineKind`, `marker_ref`.
- **`viewport.rs` & `scale.rs`**: `Viewport` (zoom, pan, `visible_range`) and `PriceScale` (linear/log).
- **`drawings.rs`**: Interactive chart drawing tools (`Anchor`, `Drawing`, `Shape`, `Tool`).

## 3. `tr-macos` (`crates/macos/src/`)
- **`send_desktop_notification(title, subtitle, body, sound)`**: Native macOS banner notifications.
- **`show_system_modal_alert(title, body, is_buy)`**: Native macOS alert modal for live BUY/SELL signals.
- **`play_loud_alarm_sequence(is_buy)`**: Audio alert sequence on signal execution.
# Chapter 4: `us-qfex-trader` (`app/src/`) — Desktop UI & Async Worker

## 1. `action.rs` — Shared UI Actions
- **`Action`**: `OpenChart`, `OpenTicker`, `AddToWatchlist`, `SyncWatchlist(Vec<String>)`, `LinkedSymbol`, `Command(String)`, `ShowStratChart(String, Timeframe)`.

## 2. `app.rs` (`TerminalApp`)
- **Startup (`App::new`):** Loads `settings.json`, filters out `ANT-USD`/`OMH-USD`, and syncs `app.watchlist` directly from `trading_system.json` (`active_symbols`, capped at 6).
- **Action Dispatch:** `Action::SyncWatchlist(syms)` replaces `self.watchlist` with the exact 6 promoted symbols and persists `settings.json`. `Action::ShowStratChart(s, tf)` opens `BacktestPaneState` on `tf`.

## 3. `app/chrome.rs` — Sidebar & Status Strip
- **Watchlist:** Renders the 6 `self.watchlist` symbols with 24h QFEX quotes.
- **Backtest Results & Winning Strats:** Reads `tr_strategy::symbol_promoted_stats(&sec.ticker)` for each symbol in `self.watchlist`, dynamically measures ticker width so the `★ <interval>` badge never overlaps, and maps all intervals (`M4..M59, H1, H6`) to their exact `Timeframe`.

## 4. `strategy_view.rs` & `backtest_view.rs`
- **`strategy_panel`:** Syncs `BotRunner::get_snapshot()` into `StrategyPaneState`, populates `sweep_results` from `snap.top_six_candidates`, and emits `Action::SyncWatchlist` when `last_backtest_completed_ts` updates.
- **`BacktestPaneState::new`:** Opens dedicated `is_backtest_chart = true` chart with `show_strategy_markers = true` on the exact promoted `Timeframe`.

## 5. `worker.rs` — Async Background Bridge
- **`default_limit(tf)` / `initial_limit(tf)`:** Requests `5,000` bars for all strategy timeframes (`M1..M59, H1, H6`).
- **`Request::SyncPaperTrading`:** Reads `paper_trader_state.json` snapshot into the portfolio view.

---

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

---

## 7. Deep-Dive Mathematical & Execution Specifications

### 7.1 DRBT-Grid Donchian & Cross Formulas
Given `bars[i - grid_lookback .. i]` on any timeframe `T ∈ {4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 1h}`:
- `hh = max(high)`, `ll = min(low)`, `span = (hh - ll).max(1e-9)`.
- Grid levels `L_k = ll + (k / grid_intervals) * span` for `k ∈ 0..=grid_intervals`.
- **Causal Open-Cross:** A `long_signal` fires on bar `i` when `bar[i].open` crosses above a qualifying grid level `L_k` (e.g. `LowerHalfCross`: `k <= grid_intervals / 2`; `AnyGridCross`: any `k`).
- **Exit Cross:** A `close_signal` fires when `bar[i].open` crosses below the configured exit level (`TopBreakdown` or `AnyGridCrossDown`).

### 7.2 Position Sizing, Slippage & Fee Math
- **Available Cash:** `available_cash = self.paper_balance.max(0.0)`.
- **Entry Price (with 2 bps slippage):** `entry_price = current_price * 1.0002`.
- **Unit Cost (with 10 bps QFEX taker fee):** `unit_cost = entry_price + (entry_price * 0.0010)`.
- **Fractional Lot Size (`0.001` step, `1.0x` zero leverage):**
  `qty = ((available_cash / unit_cost) * 1000.0).floor() / 1000.0`.
- **Exit PnL:**
  - `exit_price = current_price * 0.9998`
  - `costs = entry_notional * 0.0010 + exit_notional * 0.0010`
  - `net_pnl = (exit_price - entry_price) * qty - costs`
  - `paper_balance += qty * exit_price - exit_comm`

### 7.3 JEPA 8-D Latent Model (`jepa.rs`)
- **Feature Vector `x_t ∈ ℝ^8`:**
  1. `log_ret = ln(close_t / close_{t-1})`
  2. `range = (high_t - low_t) / close_{t-1}`
  3. `body = (close_t - open_t) / close_{t-1}`
  4. `upper_wick = (high_t - max(open_t, close_t)) / close_{t-1}`
  5. `lower_wick = (min(open_t, close_t) - low_t) / close_{t-1}`
  6. `vol_ratio = clamp(volume_t / avg_vol, 0..5) / 5 - 0.2`
  7. `dct_c1 = tanh(low-freq DCT-II of last 10 log_rets)`
  8. `dct_c2 = tanh(high-freq DCT-II of last 10 log_rets)`
- **Regularization:** Elastic identity pull + VICReg-style variance floor prevents representation collapse on flat/constant bars.
- **Gates:**
  - **Entry:** Veto if `AI == SELL` or `(JEPA == BEARISH && confidence >= 0.55)`.
  - **Exit:** Hard `STOP_LOSS` / `TRAILING_STOP` never overridden. `TAKE_PROFIT` / `OPEN_CROSSED_GRID_DOWN` extend if `(JEPA == BULLISH && confidence >= 0.60)` or `(AI == BUY && JEPA != BEARISH)`, arming `trailing_armed = true` and updating `peak_price`.

### 7.4 Troubleshooting & Recovery
- **QFEX `429` / `503`:** Handled automatically by `send_get_with_retry` (`Retry-After` + exponential backoff). Backfill resumes from `earliest_bar_ts` on the next tick.
- **Check DB Progress:**
  ```sh
  sqlite3 ~/Library/Application\ Support/us-qfex-trader/bars.sqlite3 \
    "SELECT COUNT(DISTINCT symbol), COUNT(*), datetime(MAX(ts), 'unixepoch') FROM bars WHERE tf = '1m';"
  ```
- **Free Build Cache:** `cargo clean` frees `target/` (~17–19 GB) without affecting `/Applications/US-QFEX Alpha Momentum Trader.app`.

---

## 8. Exhaustive Reference: Intervals, Modes, Environment & UI

### 8.1 Strategy Intervals & `Timeframe` Mapping
| Minutes | `Timeframe` Variant | Label | Min `1m` Bars for `120` Candles |
|---|---|---|---|
| `4` | `Timeframe::M4` | `4m` | `480` |
| `7` | `Timeframe::M7` | `7m` | `840` |
| `9` | `Timeframe::M9` | `9m` | `1,080` |
| `14` | `Timeframe::M14` | `14m` | `1,680` |
| `19` | `Timeframe::M19` | `19m` | `2,280` |
| `29` | `Timeframe::M29` | `29m` | `3,480` |
| `44` | `Timeframe::M44` | `44m` | `5,280` |
| `59` | `Timeframe::M59` | `59m` | `7,080` |
| `60` | `Timeframe::H1` | `1h` | `7,200` |

### 8.2 Environment Variables
- `QFEX_API_BASE`: Override QFEX REST base URL (default `https://api.qfex.com`).
- `QFEX_PUBLIC_KEY` / `QFEX_SECRET_KEY`: QFEX API credentials (falls back to macOS Keychain).
- `TR_HISTORY_LIMIT`: Override `default_limit(tf)` (`5,000` bars).
- `TR_PROVIDER`: Override market-data provider (`sample` for offline testing).

### 8.3 Thermal & CPU Governance (`governor.rs`)
- `detect_cpu_topology()`: Detects Apple Silicon E-cores and limits parallel interval sweep workers to `e_cores.min(intervals.len()).max(1)`.
- `apply_cooling_qos()` & `pace_for_cooling(thermal)`: Pins background sweep threads to Darwin background QoS and paces loops when thermal pressure rises.

### 8.4 Desktop UI Panes & Shortcuts
- **Sidebar (`chrome.rs`):** `Watchlist` (exact Top-6), `Backtest Results & Winning Strats` (clicking opens `BacktestPaneState` on the exact promoted `Timeframe`), `Portfolio`, `Positions` (`POS`), `Orders` (`ORD`), `Accounts` (`ACCT`), `Brokerage Settings`.
- **Shortcuts:** `⌘K` (Command Palette), `F5` (Watchlist), `F12` (Frame Timing), `Esc` (Close active modal/ticket).

---

## 9. Edge Cases, Failure Modes & Invariant Guarantees

1. **Zero-Duplicate & Closed-Bar Immutability:**
   - `bars.sqlite3` enforces `PRIMARY KEY (symbol, tf, ts)` and `ON CONFLICT (symbol, tf, ts) DO UPDATE SET ... WHERE bars.ts >= (strftime('%s', 'now') - 120)`.
   - **Why:** Live forming candles update accurately as ticks arrive, while closed historical bars (`> 120s` old) are strictly immutable across backfills, hourly delta top-ups, and `tick()` runs.
2. **Open-Position Protection During Symbol Rotation:**
   - If `active_symbol` drops out of `top_six` while holding an open position, `run_backtest_scheduler` does **not** force-close or abandon it.
   - `tick()` always appends `self.positions.keys()` to `symbols_to_check`, managing the position until exit, after which the removed symbol is no longer evaluated.
3. **Hard-Stop Supremacy Over JEPA/AI:**
   - `STOP_LOSS` and `TRAILING_STOP` execute unconditionally before any JEPA/AI exit check.
   - JEPA/AI can only extend soft exits (`TAKE_PROFIT`, `OPEN_CROSSED_GRID_DOWN`), and any extension immediately sets `trailing_armed = true` and updates `peak_price` to lock in gains.
4. **Single-Position Portfolio Lock:**
   - `MAX_CONCURRENT_POSITIONS = 1` ensures `~98%` of `paper_balance` is never double-allocated across simultaneous signals in the 6-symbol watchlist.
5. **Transient QFEX `429` / `503` Resilience:**
   - `pace_request()` (`>= 1s`) + `send_get_with_retry()` (`Retry-After` + exponential backoff) prevent rate-limit bans, and transient `503` upstream resets are surfaced in `status_message` without halting ingestion or paper trading.
