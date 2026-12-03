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

