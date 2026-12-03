# US-QFEX Alpha Momentum Trader — Complete Engineering & Operations Manual

## 1. System Architecture & Runtime Topology

- **Binary:** `us-qfex-trader` (`/Applications/US-QFEX Alpha Momentum Trader.app/Contents/MacOS/us-qfex-trader`)
- **State Directory:** `~/Library/Application Support/us-qfex-trader/`
- **Workspace Crates:**
  - `crates/core` (`tr-core`): `Bar`, `Timeframe`, `AssetClass`, `Security`, technical indicators.
  - `crates/data` (`tr-data`): QFEX REST/WebSocket client (`qfex.rs`), SQLite `BarCache` (`cache.rs`), 24h market-data aggregator (`markets.rs`).
  - `crates/strategy` (`tr-strategy`): DRBT-Grid signal engine, `RiskTracker`, walk-forward `optimizer.rs`, self-supervised `jepa.rs`, `trading_agents.rs`, `PaperTradingBot` (`bot.rs`), `BotRunner` (`runner.rs`).
  - `crates/broker` (`tr-broker`): Order/portfolio abstractions and local secret store.
  - `crates/chart` (`tr-chart`): `wgpu` candlestick, PGRID overlay, and trade-marker renderer.
  - `crates/macos` (`tr-macos`): macOS native notifications, modal alerts, and audio alarms.
  - `app` (`us-qfex-trader`): Desktop GUI (`eframe`/`egui`), Watchlist, Strategy Lab, Backtest Runner, and `Worker` async bridge.

---

## 2. Configuration & State Schemas

### 2.1 `trading_system.json`
| Field | Type | Purpose |
|---|---|---|
| `active_symbol` | `String` | Primary promoted QFEX symbol (e.g. `"ZS-USD"`). |
| `active_symbols` | `Vec<String>` | Exact Top-6 promoted symbols from the latest backtest cycle. |
| `market` | `String` | Always `"QFEX"`. |
| `minute_intervals` | `Vec<usize>` | `[4, 7, 9, 14, 19, 29, 44, 59, 60]`. |
| `mode` | `String` | `"PAPER"`. |
| `portfolio_allocation` | `f64` | `0.95` (95%–98% cash allocation). |
| `research_workers` | `usize` | Parallel E-core worker count. |
| `max_cpu_percent` | `f64` | Thermal/CPU ceiling (`78.0`). |

### 2.2 `paper_trader_state.json`
| Field | Type | Purpose |
|---|---|---|
| `version` | `u32` | Schema version (`1`). |
| `active_symbol` | `String` | Currently tracked primary symbol. |
| `active_interval` | `usize` | Promoted interval in minutes (`4, 7, 9, 14, 19, 29, 44, 59, 60`). |
| `active_params` | `StrategyParams` | `grid_lookback`, `grid_intervals`, `entry_mode`, `exit_mode`, `stop_loss_pct`, `take_profit_pct`, `trailing_activation_pct`, `trailing_stop_pct`. |
| `running` | `bool` | Whether `PaperTradingBot::tick()` is active. |
| `positions` | `HashMap<String, OpenPosition>` | Open positions keyed by QFEX symbol (`MAX_CONCURRENT_POSITIONS = 1`). |
| `paper_balance` | `f64` | Available USD cash (`$100.00` starting balance). |
| `last_backtest_completed_ts` | `Option<i64>` | Unix timestamp of last completed 60m backtest cycle. |
| `status_message` | `String` | Latest execution/quote status. |

---

## 3. Market Data, Rate Limiting & SQLite Immutability (`crates/data`)

### 3.1 QFEX Client (`qfex.rs`)
- **Base URL:** `https://api.qfex.com` (overridable via `QFEX_API_BASE`).
- **Symbol Normalization:** `to_qfex_symbol("NVDA") -> "NVDA-USD"`. `ANT-USD` and `OMH-USD` are permanently excluded.
- **Pacing (`pace_request`):** Enforces `>= 1,000ms` between HTTP requests.
- **Retry (`send_get_with_retry`):** Parses `Retry-After` on `429` and applies exponential backoff (`2^attempt`s) on `429` / `503`.
- **Range Fetch (`fetch_1m_candles_range`):** Queries `/candles/{sym}?resolution=1MIN&fromISO=...&toISO=...`, sorts by `ts`, deduplicates by `ts`.

### 3.2 `BarCache` (`cache.rs`)
- **SQLite Schema (`bars.sqlite3`, WAL mode):**
  ```sql
  CREATE TABLE bars (
      symbol TEXT NOT NULL, tf TEXT NOT NULL, ts INTEGER NOT NULL,
      o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL, c REAL NOT NULL, v REAL NOT NULL,
      PRIMARY KEY (symbol, tf, ts)
  ) WITHOUT ROWID;
  ```
- **Immutability:** `store()` uses `INSERT INTO bars ... ON CONFLICT (symbol, tf, ts) DO NOTHING`. Stored candles can never be modified.
- **Backfill & Delta:**
  - `bar_count(sym, M1) < 7200` → backfills `1,000`-bar chunks backwards from `earliest_bar_ts` (`MIN(ts)`).
  - `bar_count >= 7200` → skips if `now_ts - latest_bar_ts < 3600`, else fetches delta since `latest_bar_ts`.

---

## 4. Strategy, Walk-Forward & Paper Execution (`crates/strategy`)

### 4.1 DRBT-Grid Open-Cross & Walk-Forward (`optimizer.rs`)
- **Intervals:** `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 1h (60)`.
- **Hard 120-Bar Rule:** `run_interval_sweep_with_hourly` skips any interval where `eval_bars.len() < 120`.
- **Evidence Gate:** `MIN_PROMOTION_TRADES = 1`.
- **Top-6 Ranking (`rank_top_six_candidates`):** Qualifies `total_trades >= 3 && win_rate >= 80.0 && total_return_pct > 0.0`, sorts by qualification → `win_rate` → `total_return_pct`, keeps top 6.

### 4.2 Live Paper Execution (`bot.rs::tick`)
- **Multi-Symbol Scan:** Evaluates all 6 `active_symbols` from `trading_system.json` + any open position.
- **Sizing & Fees:** `1.0x` zero leverage, `0.001` fractional lot step, `±0.02%` slippage, `0.10%` taker / `0.05%` maker QFEX fee.
- **Hard Position Limit:** `MAX_CONCURRENT_POSITIONS = 1`.
- **Symbol Rotation:** When `run_backtest_scheduler` finishes, if `active_symbol` is not in `top_six` and is flat, `active_symbol` switches to `top_six[0]`. Open positions on removed symbols are managed until exit.

---

## 5. JEPA & Native AI Agents (`jepa.rs`, `trading_agents.rs`)

- **8-D Latent Encoder:** `[log_ret, range, body, upper_wick, lower_wick, vol_ratio, dct_c1, dct_c2]`.
- **Signal-Only Triggering:** Never triggered by fetches, ingestion, or backtests—only on live `BUY`/`EXIT` signals or manual Strategy Lab runs.
- **Entry Gate:** Vetoes `BUY` if AI stance is `SELL` or JEPA is `BEARISH` with `confidence >= 55%`.
- **Exit Gate:** Hard `STOP_LOSS` and `TRAILING_STOP` execute immediately. `TAKE_PROFIT` and `OPEN_CROSSED_GRID_DOWN` hold to extend profit take if JEPA is `BULLISH` (`confidence >= 60%`) or AI is `BUY` (and JEPA != `BEARISH`), arming `trailing_armed = true` and updating `peak_price`.
- **LLM Config:** `chat_template_kwargs: { "enable_thinking": false }`, `max_tokens: 256`, ticker-isolated `agent_memory.json`, LaTeX stripped.
