# US-QFEX-Alpha-Momentum-Trader

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/macOS-Apple%20Silicon-blue.svg)](https://www.apple.com/mac/)
[![License](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-green.svg)](Cargo.toml)
<img width="1461" height="879" alt="Screenshot 2026-12-04 at 9 15 06 AM" src="https://github.com/user-attachments/assets/7346b32a-efcf-402a-9543-152e6bc5c170" />

**24×7 US Equities Algorithmic Trading Platform in Rust** — featuring a deterministic **DRBT-Grid** walk-forward backtester & optimizer, **Self-Supervised JEPA** market-state predictor, **multi-agent AI** signal gating, **SQLite** immutable `1m` market-data cache, **`wgpu`** GPU-accelerated charting, and **zero-leverage** (`1.0x`) QFEX paper execution.


## Requirements

macOS 14 or newer, Rust 1.85 or newer, and the system libraries required by the Rust dependencies. Apple Silicon is the primary target.

## Key Features

- **DRBT-Grid Strategy Engine**: QFEX `1m` candles aggregated into `44m` outside US open session hours (`< 08:30 ET` / `>= 16:00 ET` / weekends) and full `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 6h` during US pre-open & open (`08:30–16:00 ET` Mon–Fri), with Donchian quartile grid tests, optimized `min_rel_volume` (`0.15x–2.00x`), causal next-bar backtesting, and local paper-fill execution.
- **Self-Supervised JEPA (`jepa.rs`)**: 8-D latent market-state predictor using log returns and 10-bar DCT-II frequency rhythm, with elastic identity regularization, VICReg-style variance floor, persistent `jepa_weights.json`, and strict `BULLISH` (`score > 0.002`, non-collapsed) entry gating.
- **Native AI Agents**: 4-stage DRBT-Grid analysis pipeline (`Technical Analyst` → `Bull & Bear Researchers` → `Risk Manager` → `Portfolio Manager`) running on NVIDIA NIM or a local OpenAI-compatible gateway, triggered on live BUY/EXIT signals or manually in Strategy Lab.
- **Stealth Recursive Observer**: Non-blocking background observer (E-core QoS) that distills multi-agent reasoning traces via a local model into `local_reasoning_adapter.jsonl` for continuous learning.
- **Persistent Logging & Quiet Execution**: Plain-text runtime logs written to `~/Library/Application Support/us-qfex-trader/trader.log` without intrusive desktop popups, modal dialogs, or audio alarms.

## Quick start

```sh
git clone https://github.com/ProperProperProper/US-QFEX-Alpha-Momentum-Trader.git
cd US-QFEX-Alpha-Momentum-Trader
cargo run --release
```

For the sample provider, run `TR_PROVIDER=sample cargo run --release`.

## Safety and limitations

Review `trading_system.json`, market-data provider settings, and execution mode before use. Use paper mode for evaluation. Backtests and simulated results do not predict future performance; this software is not financial advice.

---

> **Benchmark:** Structured after institutional event-driven trading systems (NautilusTrader-style separation of **Data**, **Cache**, **Strategy/Risk**, **Execution**, and **UI**), documenting every data contract, invariant, mathematical formula, state transition, and operational procedure in `US-QFEX-Alpha-Momentum-Trader`.

---

## Table of Contents
1. [System Architecture & Concurrency Model](#1-system-architecture--concurrency-model)
2. [Domain Types & Data Contracts](#2-domain-types--data-contracts)
3. [QFEX Adapter, Rate Limiting & Resilience](#3-qfex-adapter-rate-limiting--resilience)
4. [Cache & Immutable Bar Storage (`bars.sqlite3`)](#4-cache--immutable-bar-storage-barssqlite3)
5. [Strategy Engine & Simulation-Live Parity](#5-strategy-engine--simulation-live-parity)
6. [Walk-Forward Optimization & Additive Watchlist Promotion](#6-walk-forward-optimization--additive-watchlist-promotion)
7. [Live Paper Execution & Risk State Machine](#7-live-paper-execution--risk-state-machine)
8. [Self-Supervised JEPA & Multi-Agent AI Pipeline](#8-self-supervised-jepa--multi-agent-ai-pipeline)
9. [Desktop UI (`us-qfex-trader`) & Async Worker Bridge](#9-desktop-ui-us-qfex-trader--async-worker-bridge)
10. [Operational Runbook, Diagnostics & Recovery](#10-operational-runbook-diagnostics--recovery)
11. [Function-by-Function Annotated Reference](#11-function-by-function-annotated-reference)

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
| `trading_system.json` | `run_backtest_scheduler` | `App::new`, `Bot::tick` | `active_symbol`, `active_symbols` (up to 40 promoted/open-position symbols), `minute_intervals`, `mode: "PAPER"` |
| `trader.log` | `init_logging()` | Diagnostics | Persistent plain-text `tracing` logs (`stderr` + file) |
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

## 6. Walk-Forward Optimization & Additive Watchlist Promotion

- **Session-Aware Interval Schedule (`active_intervals_for_ts`):**
  - Outside US open session hours (`< 08:30 ET`, `>= 16:00 ET`, or weekends): restricted to **`44m`** (`[44]`).
  - Pre-open through close (`08:30–16:00 ET`, Mon–Fri): sweeps all **`4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 6h`** (`STRATEGY_INTERVALS`) and trades the best promoted interval.
- **120-Bar Walk-Forward Minimum (`optimizer.rs`):** `if eval_bars.len() < 120 { continue; }` — an interval must have at least `120` aggregated candles to be eligible.
- **Volume & Candle Quality Gate (`grid.rs`, `optimizer.rs`):** Every `BUY` requires `volume > 0`, `volume >= min_rel_volume * avg_vol` (swept across `0.15x–2.00x` during optimization to avoid low-volume off-hours chop), `close > open`, and `high > low`.
- **Additive Profit-Beating Promotion (Hard Limit 40):**
  - Runs every **30 minutes** (`1,800s`) during `08:30–16:00 ET` and every **60 minutes** (`3,600s`) outside open session hours (persisted `last_backtest_completed_ts` is preserved across restarts).
  - Existing watchlist symbols update to better params/intervals **only if they have no open position**.
  - New qualifying symbols (`total_trades >= 3 && win_rate >= 80.0 && total_return_pct > 0.0`) whose return beats existing symbols' profit are **added** to `active_symbols` up to **40** (`MAX_WATCHLIST_SYMBOLS = 40`); once at 40, a stronger new symbol replaces the weakest non-open-position symbol.
  - Any symbol with an open position is always preserved in `active_symbols` on restart and after promotion cycles, and promoted symbols cannot be removed from the UI watchlist.

---

## 7. Live Paper Execution & Risk State Machine

```
[FLAT (positions.is_empty())]
  ├─ Scan active_symbols (up to 40, using 44m off-hours or best promoted interval in 08:30–16:00 ET)
  ├─ Ignore if bar_time == last_traded_bar_time[sym] (1 trade per signal bar)
  ├─ On long_signal (close > open, high > low, volume > 0, volume >= min_rel_volume * avg_vol):
  │    ├─ Entry Gate: Veto if AI == Sell OR JEPA is not BULLISH (conf >= 0.50, non-collapsed)
  │    └─ Pass: Local paper fill via QfexClient::with_paper_only(true) (0.001-step qty, ~98% paper_balance), persist_state()
  │
[OPEN POSITION (MAX_CONCURRENT_POSITIONS = 1)]
  ├─ Always evaluated and preserved in active_symbols on restart/promotion
  ├─ 1. Hard Exit: RiskTracker::evaluate_intrabar_exit == STOP_LOSS | TRAILING_STOP
  │       └─ Execute SELL immediately (never overridden)
  └─ 2. Soft Exit: TAKE_PROFIT | OPEN_CROSSED_GRID_DOWN
          ├─ Exit Gate: If (JEPA == BULLISH && conf >= 0.60) OR (AI == BUY && JEPA != BEARISH)
          │    └─ HOLD & EXTEND: trailing_armed = true, peak_price = max(peak_price, current_price)
          └─ Else: Execute SELL, credit paper_balance, record Trade, persist_state()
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
- **What it is:** The canonical market-data value types (`Bar`, `Series`) and market-session calendar utilities (`utc_to_sydney_time`, `is_session_trading_day`, `is_session_holiday`, `group_sessions_by_week`, `group_candles_by_date`, `aggregate_custom_daily`).
- **How it works:** `Bar { ts: i64, open, high, low, close, volume }` stores UTC Unix epoch seconds; all downstream consumers sort ascending by `ts` and deduplicate by `ts`. Session helpers map Unix timestamps to trading days, holidays, and weekly/daily aggregates.
- **How it ties in:** Every crate (`tr-data`, `tr-strategy`, `tr-chart`, `us-qfex-trader`) exchanges `Bar` and `Series` directly, ensuring zero type conversion between SQLite storage, backtesting, live paper trading, and GPU rendering.

### 1.2 `timeframe.rs` — Canonical & Strategy Timeframes
- **What it is:** `Timeframe` enum (`M1..M9, M14, M19, M29, M44, M59, H1, H6, CustomDaily`), `Timeframe::ALL`, and `Timeframe::resample(&self, bars_1m: &[Bar])`.
- **How it works:** `resample()` deterministically buckets canonical `1m` bars into aligned OHLCV intervals (`open = first.open`, `high = max`, `low = min`, `close = last.close`, `volume = sum`).
- **How it ties in:** Used by `BarCache`, `QfexClient::fetch_candles`, `PaperTradingBot`, `optimizer.rs`, and `chrome.rs` so chart timeframes and backtest intervals match 1:1.

### 1.3 `security.rs` & `catalog.rs`
- **What it is:** Instrument metadata (`AssetClass`, `YellowKey`, `Security`) and ticker validation (`looks_like_ticker`, `is_fiat`).
- **How it works:** Normalizes display tickers, market keys, and asset classes across equities, ETFs, crypto, and FX.
- **How it ties in:** `TerminalApp`, `chrome.rs`, and `BacktestPaneState` call `tr_data::security(&sym)` to resolve display keys and market metadata.

---

## 2. `tr-data` (`crates/data/src/`)

### 2.1 `qfex.rs` — QFEX 24×7 US-Equity Perpetuals Client
- **What it is:** The sole REST and WebSocket market-data and execution adapter (`QfexClient`, `QfexCredentials`) for 24×7 QFEX US-equity perpetuals (`-USD`).
- **How it works:**
  1. **Normalization & Blacklist:** `to_qfex_symbol` / `from_qfex_symbol` convert equity tickers to `<TICKER>-USD`; `fetch_single_stock_symbols` discovers active contracts while permanently excluding `ANT-USD` and `OMH-USD`.
  2. **Auth & Fees:** `QfexCredentials::from_env()` (with macOS Keychain fallback) signs requests via HMAC-SHA256 (`sign(nonce, unix_ts)`). `calculate_qfex_execution_fee` enforces `0.10%` taker / `0.05%` maker fees.
  3. **Pacing & Retry:** `pace_request()` enforces `>= 1,000ms` between HTTP calls; `send_get_with_retry()` parses `Retry-After` on `429` and applies exponential backoff on `429` / `503`.
  4. **Historical & Live Feeds:** `fetch_1m_candles_range(symbol, from_ts, to_ts)` paginates `1MIN` bars via `fromISO`/`toISO`; `fetch_candles` & `fetch_hourly_history` fetch recent bars; `start_mds_stream` streams L2 order books; `submit_zero_leverage_order` enforces `1.0x` notional checks.
- **How it ties in:** Feeds `run_discovery_scheduler`, `run_candle_ingestion_scheduler`, `PaperTradingBot::tick()`, and `Worker` quote/history refreshes.

### 2.2 `cache.rs` — SQLite `BarCache`
- **What it is:** Persistent WAL-mode SQLite store (`~/Library/Application Support/us-qfex-trader/bars.sqlite3`) holding `bars`, `qfex_symbols`, and `active_universe`.
- **How it works:**
  1. **Conflict Resolution (`store`):** Uses `ON CONFLICT (symbol, tf, ts) DO UPDATE SET ... WHERE bars.ts >= (strftime('%s', 'now') - 120)` so live forming bars update cleanly while closed historical bars remain strictly immutable.
  2. **Cursors & Counts:** `latest_bar_ts` (`MAX(ts)`), `earliest_bar_ts` (`MIN(ts)`), and `bar_count` (`COUNT(*)`) drive incremental delta top-ups and `7,200`-bar historical backfill.
  3. **Universe Persistence:** `save_active_universe` / `load_active_universe` store the active QFEX symbols while filtering out `ANT-USD` and `OMH-USD`.
- **How it ties in:** Acts as the single source of truth shared between `run_candle_ingestion_scheduler` (writer), `run_backtest_scheduler` (10k-bar reader), and `Worker::cached_bars` (instant UI chart hydration).

# Chapter 2: `tr-strategy` — DRBT-Grid, Walk-Forward Optimizer, Paper Bot & JEPA/AI

## 1. Core Strategy & Risk (`model.rs`, `signals.rs`, `risk.rs`)
- **What it is:** The deterministic DRBT-Grid Open-Cross signal generator (`evaluate_signals`), parameter schema (`StrategyParams`), interval definitions (`STRATEGY_INTERVALS`), and intrabar risk monitor (`RiskTracker`).
- **How it works:** Over `grid_lookback ∈ 5..=120` bars, constructs `grid_intervals ∈ 2..=20` Donchian levels. `evaluate_signals` emits `long_signal` / `close_signal` causally on bar-open crosses (`EntryMode` / `ExitMode`). `RiskTracker::evaluate_intrabar_exit(current_price)` checks `STOP_LOSS`, `TRAILING_STOP`, and `TAKE_PROFIT` (`0.2%` parameter step grid).
- **How it ties in:** Shared identically by `run_backtest` (historical simulation), `optimizer.rs` (sweep), and `PaperTradingBot::tick()` (live paper execution) to guarantee simulation-live parity.

## 2. Walk-Forward Optimizer (`optimizer.rs`)
- **What it is:** Multi-threaded E-core parameter and interval sweep engine (`run_interval_sweep_with_hourly`, `evaluate_alpha_strat_qualification`).
- **How it works:** Distributes `active_intervals_for_ts` (`44m` off-hours, `4m..6h` during `08:30–16:00 ET` Mon–Fri) across Apple Silicon E-cores under Darwin background QoS (`apply_cooling_qos`, `pace_for_cooling`). Enforces `eval_bars.len() >= 120`, sweeps `min_rel_volume` (`0.15x–2.00x`), and ranks candidates by `total_return_pct` and `win_rate`.
- **How it ties in:** Invoked every 30 minutes during open session (`1,800s`) and every 60 minutes off-hours (`3,600s`) by `run_backtest_scheduler` (and manually in Strategy Lab).

## 3. `PaperTradingBot` (`bot.rs`) & `BotRunner` (`runner.rs`)
- **What it is:** The unattended 24×7 autonomous paper-trading state machine (`PaperTradingBot`) and its background Tokio runner (`BotRunner`), persisting to `paper_trader_state.json` and `trading_system.json`.
- **How it works:**
  1. **Discovery (`run_discovery_scheduler`):** Daily/manual QFEX universe refresh → `active_universe`.
  2. **Ingestion (`run_candle_ingestion_scheduler`):** Backfills `1,000`-bar `1m` chunks backwards from `earliest_bar_ts` until `bar_count >= 7,200`; once complete, skips symbols `< 3,600s` old and fetches incremental deltas from `latest_bar_ts`.
  3. **Backtest (`run_backtest_scheduler`):** Runs every `1,800s` during `08:30–16:00 ET` and `3,600s` off-hours (preserving `last_backtest_completed_ts` across restarts). Updates params/intervals for existing flat symbols and additively promotes new profit-beating symbols up to `40` (`MAX_WATCHLIST_SYMBOLS`).
  4. **Execution (`tick()`):** Evaluates `active_symbols` + open positions using `QfexClient::new().with_paper_only(true)` for local paper fills, `MAX_CONCURRENT_POSITIONS = 1`, `1.0x` zero leverage, `0.001` lot step, `±0.02%` slippage, `0.10%` QFEX taker fee, volume/candle gates, and strict `BULLISH` JEPA / AI entry & exit gates.
- **How it ties in:** `BotRunner` runs continuously in the background and publishes lock-free `BotSnapshot`s to `strategy_view.rs` and `paper_trader_state.json` to `Worker::SyncPaperTrading`.

## 4. JEPA & Native AI (`jepa.rs`, `trading_agents.rs`)
- **What it is:** Self-supervised 8-D latent market-state predictor (`evaluate_jepa_with_dir`) and 4-stage multi-agent LLM pipeline (`latest_agent_decision`, `trigger_background_agent_if_stale`).
- **How it works:** `jepa.rs` encodes `[log_ret, range, body, upper_wick, lower_wick, vol_ratio, dct_c1, dct_c2]` with elastic identity regularization and a VICReg variance floor (`jepa_weights.json`). `trading_agents.rs` runs signal-only LLM inference (`enable_thinking: false`, `max_tokens: 256`, LaTeX stripped, ticker-isolated `agent_memory.json`).
- **How it ties in:** Strictly signal-only—never triggered by fetches or backtests. Requires `JEPA == BULLISH` (`score > 0.002`, non-collapsed) and `AI != SELL` for `BUY` entries (with matching causal mask parity in `evaluate_jepa_causal_mask`), and extends soft exits (`TAKE_PROFIT` / `OPEN_CROSSED_GRID_DOWN`) on `JEPA == BULLISH` (`>= 60%` conf) or `AI == BUY` while arming `trailing_armed = true` (hard `STOP_LOSS` / `TRAILING_STOP` are never overridden).
# Chapter 3: `tr-broker`, `tr-chart`, and `tr-macos`

## 1. `tr-broker` (`crates/broker/src/`)
- **What it is:** The brokerage abstraction, portfolio accounting, and local credential-store crate (`Account`, `Position`, `Order`, `InstrumentKind`, `Portfolio`).
- **How it works:** Models multi-account holdings, computes mark-to-market `Portfolio::totals()`, handles signed gateway order previews/cancellations (`client.rs`, `trading.rs`), and stores API secrets in macOS Keychain / private file stores (`secrets.rs`) with `Debug` redaction. Includes an offline deterministic simulator (`sample.rs`) for integration tests.
- **How it ties in:** Feeds `Portfolio` and `Order` types into `TerminalApp` (`portfolio_view.rs`, `trading.rs`) and `Worker::SyncPaperTrading` (`paper_trader_state.json` → `PaperFunds` / `PaperPosition`).

## 2. `tr-chart` (`crates/chart/src/`)
- **What it is:** A `wgpu` GPU-accelerated financial charting engine (`gpu.rs`, `scene.rs`, `viewport.rs`, `scale.rs`, `drawings.rs`).
- **How it works:** Pre-builds instanced GPU vertex/pyramid buffers (`SeriesGpu::build`) on a background pool (`build_gpu`), maps bar indices and prices via `Viewport` (`visible_range`) and `PriceScale` (linear/log), and renders `Candles`, `Bars`, `Line`, `Area`, volume histograms, Donchian `PGRID` overlays, and `B`/`S` trade markers at 60+ FPS.
- **How it ties in:** `ChartState` (`app/src/chart_view.rs`) and `BacktestPaneState` (`app/src/backtest_view.rs`) own `SeriesGpu` + `Viewport` instances and invoke `ChartCallback` inside `egui` paint callbacks.

## 3. `tr-macos` (`crates/macos/src/`)
- **What it is:** Native macOS window chrome, accent color, and reduce-motion integration (`crates/macos/src/`).
- **How it works:** Styles the unified titlebar/vibrancy and reads system appearance settings without blocking the async trading loop.
- **How it ties in:** Called by `TerminalApp` (`app/src/app.rs`); trade execution logs directly to `trader.log` without desktop notification popups, modal alerts, or audio alarms.

# Chapter 4: `us-qfex-trader` (`app/src/`) — Desktop UI & Async Worker

## 1. `action.rs` — Shared UI Actions
- **What it is:** Centralized UI event enum (`Action`) and legacy `FeedFilter` stub (`app/src/action.rs`).
- **How it works:** Any pane (`chrome.rs`, `strategy_view.rs`, `chart_view.rs`, `portfolio_view.rs`) emits `Vec<Action>` (`OpenChart`, `AddToWatchlist`, `SyncWatchlist(Vec<String>)`, `LinkedSymbol`, `Command(String)`, `ShowStratChart(String, Timeframe)`).
- **How it ties in:** `TerminalApp::update()` collects all emitted `Action`s each frame and dispatches them centrally, keeping pane rendering pure and decoupled from global app state.

## 2. `app.rs` (`TerminalApp`)
- **What it is:** Top-level `eframe::App` state machine owning workspace panes, `watchlist`, `quotes`, `worker`, `demo`, `prefs`, and `broker`.
- **How it works:** On startup and in `periodic()`, loads `settings.json`, purges blacklisted/legacy symbols (`ANT-USD`, `OMH-USD`), and automatically syncs `self.watchlist` from `trading_system.json` (`active_symbols`, up to 40) + open positions without requiring Strategy Lab to be open. Guards `WatchRemove` so promoted/open-position symbols cannot be removed.
- **How it ties in:** Acts as the central hub connecting user commands (`⌘K` palette, sidebar clicks, toolbar buttons) to `Worker` requests and `BotRunner` snapshots.

## 3. `app/chrome.rs` — Sidebar & Status Strip
- **What it is:** Renders the left source-list sidebar (`Watchlist`, `AI Quantitative Engine`, `Backtest Results & Winning Strats`, `Portfolio` shortcuts) and top/bottom status bars.
- **How it works:** Renders clickable collapsible headers (`Watchlist (N)` and `Backtest Results & Winning Strats (N)`) that expand/hide their lists, fetches `tr_strategy::symbol_promoted_stats(&sec.ticker)` for each symbol, dynamically measures ticker text width (`layout_no_wrap`) so the `★ <interval>` badge never overlaps, and maps every strategy interval (`4m..59m, 6h`, including `44m` and `49m`) to its exact `Timeframe`.
- **How it ties in:** Clicking a row in **Backtest Results & Winning Strats** emits `Action::ShowStratChart(ticker, tf)`, opening `BacktestPaneState` on that exact interval.

## 4. `strategy_view.rs` & `backtest_view.rs`
- **What it is:** `StrategyPaneState` (Strategy Lab / Bot control panel) and `BacktestPaneState` (dedicated per-symbol backtest chart runner).
- **How it works:** `strategy_panel` polls `BotRunner::get_snapshot()`, updates `sweep_results` from `snap.top_six_candidates`, and emits `Action::SyncWatchlist` when `last_backtest_completed_ts` advances. `BacktestPaneState::new` initializes a dedicated `is_backtest_chart = true` chart with `show_strategy_markers = true` on the promoted `Timeframe`.
- **How it ties in:** Bridges `BotRunner` (background unattended engine) to `TerminalApp` (`self.watchlist`, `settings.json`, and GPU backtest charts).

## 5. `worker.rs` — Async Background Bridge
- **What it is:** A non-blocking Tokio worker (`Worker { tx: UnboundedSender<Request>, rx: mpsc::Receiver<Response>, _rt: Runtime }`) that decouples all network I/O, SQLite cache reads, and GPU vertex-buffer builds (`SeriesGpu::build`) from the 60 FPS `eframe`/`egui` render loop.
- **How it works:**
  1. **Generation-Gated History Loads (`Request::History`):** Each pane carries a monotonically increasing `generation: u64` (`claim_series(s, pane, generation)`). If the user switches symbols or timeframes mid-flight, stale responses with older generations are dropped before touching the UI.
  2. **Cache-First + Network Refresh:** `handle()` first checks `cached_bars(s, &symbol, tf, limit)` from `bars.sqlite3`, builds the GPU pyramid on a blocking pool (`build_gpu`), and emits `Response::History` immediately—then fetches fresh bars from QFEX/provider in the background and pushes an updated `Response::History`.
  3. **`default_limit(tf)` / `initial_limit(tf)`:** Requests `5,000` bars (overridable via `TR_HISTORY_LIMIT`) across all strategy timeframes (`M1..M59, H1, H6`), ensuring charts and `BacktestPaneState` load the full walk-forward window.
  4. **`Request::SyncPaperTrading`:** Calls `tr_strategy::load_paper_account_snapshot(&data_dir())` to read `paper_trader_state.json` (cash, open positions, mark-to-market equity via `peak_price.max(entry_price)`) and emits `Response::PaperTradingSynced` into `TerminalApp` without spawning any market-data traffic.
- **How it ties in:** `TerminalApp::update()` dispatches `Request` variants on user interaction or periodic quote timers, drains `self.worker.rx.try_recv()` every frame to update `ChartState`, `self.quotes`, and `self.demo.on_paper_synced(...)`, while `BotRunner` runs independently on its own unattended Tokio thread.
