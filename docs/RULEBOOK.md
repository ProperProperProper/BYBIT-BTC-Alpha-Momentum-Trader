# US-QFEX Alpha Momentum Trader — System Specification & Rule Book

> **Scope:** Authoritative engineering specification for the 24×7 US-Equity Perpetuals (`-USD`) quantitative research, walk-forward optimization, and zero-leverage paper-execution engine.

---

## 1. System Architecture & Crate Topology

| Crate / Binary | Responsibility |
|---|---|
| `tr-core` (`crates/core`) | Canonical `Bar`, `Timeframe` (`M1..M9, M14, M19, M29, M44, M59, H1, H6`), `AssetClass`, technical indicators. |
| `tr-data` (`crates/data`) | QFEX REST/WebSocket client (`qfex.rs`), SQLite `BarCache` (`cache.rs`), 24h market-data aggregator (`markets.rs`). |
| `tr-strategy` (`crates/strategy`) | DRBT-Grid signal engine, `RiskTracker`, walk-forward `optimizer.rs`, self-supervised `jepa.rs`, `trading_agents.rs`, `PaperTradingBot` (`bot.rs`), background `BotRunner` (`runner.rs`). |
| `tr-broker` (`crates/broker`) | Order/portfolio abstractions and local secret store. |
| `tr-chart` (`crates/chart`) | GPU-accelerated (`wgpu`) candlestick, PGRID overlay, and trade-marker renderer. |
| `tr-macos` (`crates/macos`) | macOS native notifications, modal alerts, and audio alarms. |
| `us-qfex-trader` (`app`) | Desktop GUI (`eframe`/`egui`), Watchlist, Strategy Lab, Backtest Runner, and `Worker` async bridge. |

---

## 2. Market Universe & Data Ingestion (`crates/data`)

### 2.1 Universe Rules
- **Single-Source Equity Feed:** All US-equity quotes, order books, and OHLCV candles are sourced exclusively from QFEX (`https://api.qfex.com`, overridable via `QFEX_API_BASE`). Zero Yahoo Finance equity fallback.
- **Symbol Normalization:** All US equities normalize to `<TICKER>-USD` (`to_qfex_symbol`).
- **Permanent Exclusions:** `ANT-USD` and `OMH-USD` are hard-blocked in discovery, `BarCache::load_active_universe`, `run_candle_ingestion_scheduler`, and `run_backtest_scheduler`.

### 2.2 Rate Limiting & Resilience (`qfex.rs`)
- **Request Pacing:** Minimum `1,000ms` (`1s`) between QFEX HTTP requests (`pace_request`).
- **429 / Transient Handling:** `send_get_with_retry` parses `Retry-After` headers and applies exponential backoff on `429 Too Many Requests` and transient `503` upstream resets.

### 2.3 SQLite Storage & Immutability (`cache.rs`)
- **Database:** `~/Library/Application Support/us-qfex-trader/bars.sqlite3` (WAL mode).
- **Schema:** `bars (symbol TEXT, tf TEXT, ts INTEGER, o REAL, h REAL, l REAL, c REAL, v REAL, PRIMARY KEY (symbol, tf, ts)) WITHOUT ROWID`.
- **Immutability:** `BarCache::store` uses `ON CONFLICT (symbol, tf, ts) DO NOTHING`. Once a candle is persisted, it **cannot** be modified or overwritten.
- **Three Independent Schedulers (`bot.rs`):**
  1. **Discovery (`run_discovery_scheduler`):** Daily (or manual) QFEX active-symbol discovery, persisted to `active_universe`.
  2. **Candle Ingestion (`run_candle_ingestion_scheduler`):**
     - **Backfill:** Any symbol with `bar_count < 7,200` `1m` bars (~5 days) fetches `1,000`-bar chunks backwards via `fromISO` / `toISO` using `earliest_bar_ts` (`MIN(ts)`).
     - **Delta Top-Up:** Once `bar_count >= 7,200`, skips symbols whose `latest_bar_ts` is `< 3,600s` (1 hour) old, and otherwise fetches only the missing delta since `latest_bar_ts`.
  3. **Backtest / Optimization (`run_backtest_scheduler`):** Runs `60` minutes (`3,600s`) after the previous cycle completes, loading up to `10,000` `1m` bars per symbol from `bars.sqlite3`.

---

## 3. Strategy Engine & Walk-Forward Optimization (`crates/strategy`)

### 3.1 DRBT-Grid Open-Cross
- **Intervals (`STRATEGY_INTERVALS`):** `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 1h (60)`.
- **Grid Construction:** Donchian high/low over `grid_lookback` (`5..=120`) divided into `grid_intervals` (`2..=20`) quartile levels.
- **Signals (`evaluate_signals`):** Causal next-bar evaluation; `long_signal` on configured `EntryMode` (`lower_half_cross`, `any_grid_cross`, etc.), `close_signal` on configured `ExitMode` (`top_breakdown`, `any_grid_cross_down`, etc.).

### 3.2 Walk-Forward & Promotion Hard Rules
- **Minimum Interval History:** `eval_bars.len() >= 120` is required for any interval to be eligible in `run_interval_sweep_with_hourly`.
- **Parameter Search:** Full `StrategyParams` ranges (`0.2%`-step SL/TP/trailing activation/trailing stop).
- **Evidence Gate:** `MIN_PROMOTION_TRADES = 1`.
- **Top-6 Ranking (`rank_top_six_candidates`):**
  - Qualifies candidates with `total_trades >= 3`, `win_rate >= 80.0%`, and `total_return_pct > 0.0%`.
  - Sorts by qualification → `win_rate` (desc) → `total_return_pct` (desc), truncating to **6** candidates.
  - Atomically updates `trading_system.json` (`active_symbols`), GUI Watchlist (`SyncWatchlist` — exact 6-symbol replacement), and Strategy Lab `sweep_results`.

---

## 4. Live Paper Execution State Machine (`PaperTradingBot::tick`)

```
[Flat (positions.is_empty())]
   │
   ├─► Evaluate all 6 active_symbols (with each symbol's promoted interval & params)
   │      │
   │      ▼
   │   [BUY Signal (long_signal && !already_traded_bar)]
   │      │
   │      ├─► Entry Gate: AI == SELL OR (JEPA == BEARISH && conf >= 55%) ──► VETO (Stay Flat)
   │      │
   │      └─► PASS ──► Buy 0.001-step fractional qty (~98% available cash, 1.0x leverage, +0.02% slip + 0.10% fee)
   │
[Open Position (MAX_CONCURRENT_POSITIONS = 1)]
   │
   ├─► 1. Hard Risk Exit (STOP_LOSS / TRAILING_STOP) ──► IMMEDIATE SELL (Never Overridden)
   │
   └─► 2. Soft Exit (TAKE_PROFIT / OPEN_CROSSED_GRID_DOWN)
          │
          ├─► Exit Gate: (JEPA == BULLISH && conf >= 60%) OR (AI == BUY && JEPA != BEARISH)
          │      └─► HOLD & EXTEND (trailing_armed = true, peak_price updated)
          │
          └─► EXECUTE SELL (-0.02% slip + 0.10% fee, update paper_balance, persist_state)
```

### 4.1 Symbol Rotation
- When a 60-minute backtest cycle completes:
  - If `active_symbol` is no longer in `top_six` **and** has no open position, `active_symbol`, `active_interval`, and `active_params` switch to `top_six[0]`.
  - If a removed symbol **has** an open position, `tick()` continues managing it until exit, then stops trading it.

---

## 5. JEPA & Native AI Agents (`jepa.rs`, `trading_agents.rs`)

- **Self-Supervised JEPA:** 8-D latent encoder (`log_ret`, range, body, upper/lower wicks, volume ratio, 10-bar DCT-II `c1`/`c2`), elastic identity regularization, VICReg-style variance floor, persisted to `jepa_weights.json`.
- **Signal-Only Execution:** JEPA and AI agents are **never** invoked by universe discovery, candle ingestion, or backtest sweeps—only on live `BUY` / `EXIT` signals or manual Strategy Lab triggers.
- **LLM Configuration:** `chat_template_kwargs: { "enable_thinking": false }`, `max_tokens: 256`, ticker-isolated `agent_memory.json`, LaTeX stripped.

---

## 6. Operational Runbook & Health Checks

- **State Directory:** `~/Library/Application Support/us-qfex-trader/`
  - `bars.sqlite3`: Canonical `1m` + aggregated bars (`1,476,000` `1m` bars target across 205 symbols).
  - `paper_trader_state.json`: Live paper balance, active symbol/params, open positions, trade history.
  - `trading_system.json`: Current top-6 `active_symbols`.
- **Verification Commands:**
  ```sh
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets
  cargo test --workspace
  ```
