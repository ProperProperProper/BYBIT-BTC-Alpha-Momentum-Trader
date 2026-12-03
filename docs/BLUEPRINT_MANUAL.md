# US-QFEX Alpha Momentum Trader — Architecture & Operations Manual

> **Benchmark:** Structured after institutional event-driven trading systems (NautilusTrader-style separation of **Data**, **Cache**, **Strategy/Risk**, **Execution**, and **UI**), documenting every data contract, invariant, mathematical formula, state transition, and operational procedure in `US-QFEX-Alpha-Momentum-Trader`.

---

## Table of Contents
1. [System Architecture & Concurrency Model](#1-system-architecture--concurrency-model)
2. [Domain Types & Data Contracts](#2-domain-types--data-contracts)
3. [QFEX Adapter, Rate Limiting & Resilience](#3-qfex-adapter-rate-limiting--resilience)
4. [Cache & Immutable Bar Storage (`bars.sqlite3`)](#4-cache--immutable-bar-storage-barssqlite3)
5. [Strategy Engine & Simulation-Live Parity](#5-strategy-engine--simulation-live-parity)
6. [Walk-Forward Optimization & Top-6 Rotation](#6-walk-forward-optimization--top-6-rotation)
7. [Live Paper Execution & Risk State Machine](#7-live-paper-execution--risk-state-machine)
8. [Self-Supervised JEPA & Multi-Agent AI Pipeline](#8-self-supervised-jepa--multi-agent-ai-pipeline)
9. [Desktop UI (`us-qfex-trader`) & Async Worker Bridge](#9-desktop-ui-us-qfex-trader--async-worker-bridge)
10. [Operational Runbook, Diagnostics & Recovery](#10-operational-runbook-diagnostics--recovery)

---

## 1. System Architecture & Concurrency Model

### 1.1 Crate Dependency Topology
```
us-qfex-trader (app)          ──► eframe/egui desktop UI + Worker async bridge
  ├── tr-chart                ──► wgpu instanced GPU candlestick, grid & marker renderer
  ├── tr-strategy             ──► DRBT-Grid, RiskTracker, Optimizer, JEPA, AI Agents, PaperTradingBot
  │     ├── tr-data           ──► QfexClient (REST/WS), BarCache (SQLite WAL), 24h Markets
  │     ├── tr-core           ──► Bar, Timeframe, Security, AssetClass, Indicators
  │     └── tr-macos          ──► Native macOS notifications, modal alerts, audio alarms
  └── tr-broker               ──► Broker abstractions & local secret store
```

### 1.2 Threading & Execution Isolation
- **GUI Thread (`eframe`):** Never performs blocking network or SQLite writes; polls `BotRunner::get_snapshot()` and `Worker::rx` non-blockingly every frame.
- **Unattended Paper Thread (`BotRunner`):** Dedicated Tokio runtime driving `PaperTradingBot::tick()`, ensuring 24×7 market evaluation, backfill, and optimization continue uninterrupted regardless of which UI tab is open.
- **E-Core Compute Pool (`optimizer.rs` & `governor.rs`):** Interval sweeps use `std::thread::scope` pinned to Apple Silicon Efficiency cores (`apply_cooling_qos()`) with thermal pacing (`pace_for_cooling(thermal)`), keeping UI rendering at 60+ FPS.
- **Background AI Thread (`trading_agents.rs`):** Signal-triggered only; runs asynchronously so LLM latency never blocks `PaperTradingBot::tick()`.

---

## 2. Domain Types & Data Contracts

### 2.1 Core Market Primitives (`crates/core/src/`)
- **`Bar`** (`bar.rs`): `{ ts: i64, open: f64, high: f64, low: f64, close: f64, volume: f64 }`. `ts` is UTC Unix epoch seconds. All bar arrays are strictly sorted ascending and deduplicated by `ts`.
- **`Timeframe`** (`timeframe.rs`): `M1, M2, M3, M4, M5, M6, M7, M8, M9, M14, M19, M29, M44, M59, H1, H6, CustomDaily`.
  - Canonical strategy intervals (`STRATEGY_INTERVALS`): `[4, 7, 9, 14, 19, 29, 44, 59, 60]` (`4m..1h`).
  - `Timeframe::resample(&self, bars_1m: &[Bar]) -> Vec<Bar>`: Aggregates canonical `1m` bars into deterministic OHLCV buckets.

### 2.2 Strategy & Optimization Models (`crates/strategy/src/model.rs`)
- **`EntryMode`** (`snake_case`): `AnyGridCross` (default), `TopBreakout`, `UpperHalfCross`, `LowerHalfCross`.
- **`ExitMode`** (`snake_case`): `AnyGridCrossDown` (default), `TopBreakdown`, `BottomBreakdown`, `LowerHalfBreakdown`.
- **`StrategyParams`**:
  - `grid_lookback: usize` (`5..=120`)
  - `grid_intervals: usize` (`2..=20`)
  - `entry_mode: EntryMode`, `exit_mode: ExitMode`
  - `stop_loss_pct: f64`, `take_profit_pct: f64`, `trailing_activation_pct: f64`, `trailing_stop_pct: f64` (`0.2%` grid step)
- **`BacktestResult`**: `{ symbol, interval, params, trades, total_return_pct, win_rate, profit_factor, max_drawdown, total_trades, sharpe, ending_equity }`.

### 2.3 Persistent Runtime Files (`~/Library/Application Support/us-qfex-trader/`)
| File | Writer | Reader | Key Fields & Invariants |
|---|---|---|---|
| `bars.sqlite3` | `BarCache` | `Bot`, `Worker`, `Backtest` | `bars`, `qfex_symbols`, `active_universe` (WAL mode) |
| `paper_trader_state.json` | `PaperTradingBot` | `UI`, `Worker`, `Bot` | `version: 1`, `active_symbol`, `active_interval`, `active_params`, `running`, `positions`, `paper_balance`, `trade_history`, `last_backtest_completed_ts` |
| `trading_system.json` | `run_backtest_scheduler` | `App::new`, `Bot::tick` | `active_symbol`, `active_symbols` (exact Top-6), `minute_intervals`, `mode: "PAPER"` |
| `strategies/*.json` | `save_symbol_strategy` | `chrome.rs`, `Bot::tick` | Promoted interval, params, win rate, PF, trade count, cumulative PnL |
| `jepa_weights.json` | `jepa.rs` | `jepa.rs` | Online-learned 8-D latent encoder/predictor weights |
| `agent_memory.json` | `trading_agents.rs` | `Bot::tick` | Ticker-isolated AI stances (`Buy`/`Hold`/`Sell`) & lessons |

---

## 3. QFEX Adapter, Rate Limiting & Resilience

- **Single-Source Equity Policy:** All US equities normalize to `<TICKER>-USD` (`to_qfex_symbol`). Zero Yahoo Finance equity fallback.
- **Permanent Blacklist:** `ANT-USD` and `OMH-USD` are rejected in `fetch_single_stock_symbols`, `load_active_universe`, `run_candle_ingestion_scheduler`, and `run_backtest_scheduler`.
- **Rate Limiting (`qfex.rs`):**
  - `pace_request()`: Enforces `>= 1,000ms` between consecutive QFEX REST calls.
  - `send_get_with_retry()`: Parses `Retry-After` on `429` and applies exponential backoff (`2^attempt` seconds) on `429` / `503` upstream resets.
- **Historical Pagination (`fetch_1m_candles_range`):** Queries `/candles/{sym}?resolution=1MIN&fromISO=...&toISO=...` for `[from_ts, to_ts]`, sorting and deduplicating by `ts`.
- **Fee Schedule:** `QFEX_STOCK_TAKER_FEE_RATE = 0.0010` (10 bps), `QFEX_STOCK_MAKER_FEE_RATE = 0.0005` (5 bps).

---

## 4. Cache & Immutable Bar Storage (`bars.sqlite3`)

### 4.1 Schema
```sql
CREATE TABLE bars (
    symbol TEXT NOT NULL, tf TEXT NOT NULL, ts INTEGER NOT NULL,
    o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL, c REAL NOT NULL, v REAL NOT NULL,
    PRIMARY KEY (symbol, tf, ts)
) WITHOUT ROWID;
```

### 4.2 Conflict Resolution & Immutability (`BarCache::store`)
```sql
INSERT INTO bars (symbol, tf, ts, o, h, l, c, v) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT (symbol, tf, ts) DO UPDATE SET
    o = excluded.o, h = excluded.h, l = excluded.l, c = excluded.c, v = excluded.v
WHERE bars.ts >= (strftime('%s', 'now') - 120)
```
- **Why:** Closed historical bars (`ts < now - 120s`) are strictly immutable and can never be altered by backfill or delta sweeps, while the currently-forming live bar (`ts >= now - 120s`) updates accurately as ticks arrive.

### 4.3 Three Independent Schedulers (`bot.rs`)
1. **Discovery (`run_discovery_scheduler`):** Daily/manual active-symbol discovery from QFEX `/contracts` → `active_universe`.
2. **Candle Ingestion (`run_candle_ingestion_scheduler`):**
   - **Backfill:** If `bar_count(sym, M1) < 7,200` and `earliest_bar_ts` (`MIN(ts)`) exists, fetches `1,000`-bar `1m` chunks backwards `[min_ts - 60_000, min_ts]` via `fetch_1m_candles_range`.
   - **Delta Top-Up:** Once `bar_count >= 7,200`, skips symbols where `now_ts - latest_bar_ts < 3,600` (1 hour), and otherwise fetches only the missing delta since `latest_bar_ts`.
3. **Backtest (`run_backtest_scheduler`):** Runs `3,600s` (60m) after `last_backtest_completed_ts`, loading up to `10,000` `1m` bars per symbol from `bars.sqlite3`.

---

## 5. Strategy Engine & Simulation-Live Parity

Both `run_backtest` and `PaperTradingBot::tick()` share the exact same signal and risk primitives:
1. **Donchian Grid:** Over `bars[i - grid_lookback .. i]`, `hh = max(high)`, `ll = min(low)`, `span = (hh - ll).max(1e-9)`, and `L_k = ll + (k / grid_intervals) * span` for `k ∈ 0..=grid_intervals`.
2. **Causal Open-Cross (`evaluate_signals`):** `long_signal` fires when `bar[i].open` crosses above a qualifying grid level `L_k`; `close_signal` fires when `bar[i].open` crosses below the configured exit level.
3. **Execution Parity:**
   - Entry fill: `entry_price = current_price * 1.0002` (+2 bps slippage).
   - Exit fill: `exit_price = current_price * 0.9998` (-2 bps slippage).
   - Commission: `notional * 0.0010` per side (`calculate_qfex_execution_fee(notional, false)`).
   - Lot rounding: `qty = ((available_cash / unit_cost) * 1000.0).floor() / 1000.0` (`0.001` step, `1.0x` zero leverage).

---

## 6. Walk-Forward Optimization & Top-6 Rotation

- **120-Bar Walk-Forward Minimum (`optimizer.rs`):** `if eval_bars.len() < 120 { continue; }` — an interval must have at least `120` aggregated candles (`480` `1m` bars for `4m`, up to `7,200` `1m` bars for `1h`) to be eligible.
- **Evidence Gate:** `MIN_PROMOTION_TRADES = 1`.
- **Top-6 Ranking (`rank_top_six_candidates`):**
  - Qualifies candidates with `total_trades >= 3 && win_rate >= 80.0 && total_return_pct > 0.0`.
  - Sorts by `(qualified DESC, win_rate DESC, total_return_pct DESC)` and truncates to **6**.
- **Atomic Rotation:** Updates `trading_system.json` (`active_symbols`). If `active_symbol` is no longer in `top_six` and holds no open position, `active_symbol`, `active_interval`, and `active_params` switch to `top_six[0]`. Any open position on a removed symbol is managed until exit, then dropped.

---

## 7. Live Paper Execution & Risk State Machine

```
[FLAT (positions.is_empty())]
  ├─ Scan all 6 active_symbols (with each symbol's promoted interval & params)
  ├─ Ignore if bar_time == last_traded_bar_time[sym] (1 trade per signal bar)
  ├─ On long_signal:
  │    ├─ Entry Gate: Veto if AI == Sell OR (JEPA == BEARISH && conf >= 0.55)
  │    └─ Pass: Buy 0.001-step qty (~98% paper_balance), persist_state()
  │
[OPEN POSITION (MAX_CONCURRENT_POSITIONS = 1)]
  ├─ Always evaluated even if symbol was rotated out of Top-6
  ├─ 1. Hard Exit: RiskTracker::evaluate_intrabar_exit == STOP_LOSS | TRAILING_STOP
  │       └─ Execute SELL immediately (never overridden)
  └─ 2. Soft Exit: TAKE_PROFIT | OPEN_CROSSED_GRID_DOWN
          ├─ Exit Gate: If (JEPA == BULLISH && conf >= 0.60) OR (AI == BUY && JEPA != BEARISH)
          │    └─ HOLD & EXTEND: trailing_armed = true, peak_price = max(peak_price, current_price)
          └─ Else: Execute SELL, credit paper_balance, record Trade + SignalAlert, persist_state()
```

---

## 8. Self-Supervised JEPA & Multi-Agent AI Pipeline

- **8-D Latent Encoder (`jepa.rs`):** `[log_ret, range, body, upper_wick, lower_wick, vol_ratio, dct_c1, dct_c2]` where `dct_c1`/`dct_c2` are 10-bar DCT-II frequency coefficients.
- **Collapse Prevention:** Elastic identity regularization + VICReg-style variance floor; weights persisted incrementally to `jepa_weights.json`.
- **Signal-Only Triggering:** Never triggered by universe discovery, candle ingestion, or backtests—only on live `BUY`/`EXIT` signals or manual Strategy Lab runs.
- **LLM Hygiene (`trading_agents.rs`):** `chat_template_kwargs: { "enable_thinking": false }`, `max_tokens: 256`, ticker-isolated `agent_memory.json`, LaTeX stripped.

---

## 9. Desktop UI (`us-qfex-trader`) & Async Worker Bridge

- **Startup Sync (`app.rs`):** `App::new` loads `trading_system.json` (`active_symbols`, capped at 6) directly into `self.watchlist`.
- **Live Sync (`strategy_view.rs`):** `strategy_panel` populates `sweep_results` from `snap.top_six_candidates` and emits `Action::SyncWatchlist` when `last_backtest_completed_ts` updates.
- **Sidebar (`chrome.rs`):** Renders the exact 6-symbol `Watchlist` and `Backtest Results & Winning Strats` with dynamic `★ <interval>` badge layout and exact `Timeframe` mapping (`M4..M59, H1, H6`).
- **History Limit (`worker.rs`):** `default_limit(tf)` requests `5,000` bars for all strategy timeframes.

---

## 10. Operational Runbook, Diagnostics & Recovery

```sh
# 1. Verify process, paper state, and SQLite backfill progress
pgrep -fl us-qfex-trader
cat ~/Library/Application\ Support/us-qfex-trader/paper_trader_state.json
sqlite3 ~/Library/Application\ Support/us-qfex-trader/bars.sqlite3 \
  "SELECT COUNT(DISTINCT symbol) AS symbols, COUNT(*) AS bars_1m, datetime(MAX(ts), 'unixepoch') AS latest_utc FROM bars WHERE tf = '1m';"

# 2. Full verification before release
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace

# 3. Release build & macOS deploy
cargo build --release -p us-qfex-trader
pkill -x us-qfex-trader || true
cp -f target/release/us-qfex-trader "/Applications/US-QFEX Alpha Momentum Trader.app/Contents/MacOS/us-qfex-trader"
open -a "/Applications/US-QFEX Alpha Momentum Trader.app"
```

---

## 11. Function-by-Function Annotated Reference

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
  - `store(&mut self, symbol: &str, tf: Timeframe, bars: &[Bar]) -> Result<()>`: Uses `ON CONFLICT (symbol, tf, ts) DO NOTHING` — stored candles are **immutable**.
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
- **What it is:** A non-blocking Tokio worker (`Worker { tx: UnboundedSender<Request>, rx: mpsc::Receiver<Response>, _rt: Runtime }`) that decouples all network I/O, SQLite cache reads, and GPU vertex-buffer builds (`SeriesGpu::build`) from the 60 FPS `eframe`/`egui` render loop.
- **How it works:**
  1. **Generation-Gated History Loads (`Request::History`):** Each pane carries a monotonically increasing `generation: u64` (`claim_series(s, pane, generation)`). If the user switches symbols or timeframes mid-flight, stale responses with older generations are dropped before touching the UI.
  2. **Cache-First + Network Refresh:** `handle()` first checks `cached_bars(s, &symbol, tf, limit)` from `bars.sqlite3`, builds the GPU pyramid on a blocking pool (`build_gpu`), and emits `Response::History` immediately—then fetches fresh bars from QFEX/provider in the background and pushes an updated `Response::History`.
  3. **`default_limit(tf)` / `initial_limit(tf)`:** Requests `5,000` bars (overridable via `TR_HISTORY_LIMIT`) across all strategy timeframes (`M1..M59, H1, H6`), ensuring charts and `BacktestPaneState` load the full walk-forward window.
  4. **`Request::SyncPaperTrading`:** Calls `tr_strategy::load_paper_account_snapshot(&data_dir())` to read `paper_trader_state.json` (cash, open positions, mark-to-market equity via `peak_price.max(entry_price)`) and emits `Response::PaperTradingSynced` into `TerminalApp` without spawning any market-data traffic.
- **How it ties in:** `TerminalApp::update()` dispatches `Request` variants on user interaction or periodic quote timers, drains `self.worker.rx.try_recv()` every frame to update `ChartState`, `self.quotes`, and `self.demo.on_paper_synced(...)`, while `BotRunner` runs independently on its own unattended Tokio thread.
