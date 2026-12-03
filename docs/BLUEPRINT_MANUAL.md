# US-QFEX Alpha Momentum Trader — System Blueprint & Operations Manual

## 1. Executive Blueprint

`US-QFEX Alpha Momentum Trader` is a 24×7 US-Equity Perpetuals (`-USD`) quantitative trading platform built in Rust. It separates **market-data ingestion**, **walk-forward strategy optimization**, **self-supervised JEPA/AI gating**, and **zero-leverage paper execution** into deterministic, crash-safe pipelines backed by SQLite (`bars.sqlite3`) and JSON state (`paper_trader_state.json`, `trading_system.json`).

```
┌─────────────────────────────────────────────────────────────────────────┐
│                         QFEX REST / WebSocket API                       │
└───────────────┬─────────────────────────────────────┬───────────────────┘
                │ 1s pacing + 429/503 retry           │ Live quotes
                ▼                                     ▼
┌───────────────────────────────┐     ┌───────────────────────────────────┐
│  Scheduler 1: Discovery       │     │  Scheduler 2: Candle Ingestion    │
│  (Daily / Manual)             │     │  - Backfill < 7,200 1m bars       │
│  -> active_universe (SQLite)  │     │  - Delta top-up >= 3,600s         │
└───────────────┬───────────────┘     │  - Immutable ON CONFLICT IGNORE   │
                │                     └───────────────┬───────────────────┘
                ▼                                     ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                bars.sqlite3 (Canonical 1m + Aggregated TFs)             │
└───────────────┬─────────────────────────────────────┬───────────────────┘
                │ 10,000 1m bars / symbol             │ Live 1m + MTF
                ▼                                     ▼
┌───────────────────────────────┐     ┌───────────────────────────────────┐
│  Scheduler 3: Walk-Forward    │     │  PaperTradingBot::tick()          │
│  (Every 60m post-completion)  │     │  - Evaluates all 6 active_symbols │
│  - >= 120 bars / interval     │────►│  - MAX_CONCURRENT_POSITIONS = 1   │
│  - Top-6 -> trading_system    │     │  - Entry/Exit JEPA + AI Gates     │
└───────────────────────────────┘     └───────────────────────────────────┘
```

---

## 2. Data & Persistence Blueprint

All runtime state lives in `~/Library/Application Support/us-qfex-trader/`:

| File | Format | Purpose | Mutability |
|---|---|---|---|
| `bars.sqlite3` | SQLite (WAL) | `bars (symbol, tf, ts, o, h, l, c, v)` & `active_universe` | **Append-only / Immutable** (`ON CONFLICT DO NOTHING`) |
| `paper_trader_state.json` | JSON | `running`, `active_symbol`, `active_interval`, `active_params`, `paper_balance`, `positions`, `trade_history` | Updated on every trade, promotion, or status change |
| `trading_system.json` | JSON | `active_symbol`, `active_symbols` (Top-6), `minute_intervals`, `mode` | Updated atomically by `run_backtest_scheduler` |
| `strategies/*.json` | JSON | Per-symbol promoted interval, params, and backtest stats | Updated per optimization cycle |
| `jepa_weights.json` | JSON | Online-updated 8-D JEPA encoder/predictor weights | Updated incrementally on unseen bars |
| `agent_memory.json` | JSON | Ticker-isolated AI agent stances & lessons | Updated on signal-triggered AI runs |

---

## 3. Strategy & Walk-Forward Optimization Blueprint

### 3.1 DRBT-Grid Open-Cross
- **Intervals:** `4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 1h (60)`.
- **Grid:** Donchian channel (`grid_lookback ∈ 5..=120`) partitioned into `grid_intervals ∈ 2..=20` levels.
- **Causal Execution:** Signals are evaluated on closed bars (`evaluate_signals`) and executed at the next bar / live quote with `±0.02%` slippage and QFEX fees (`0.10%` taker / `0.05%` maker).

### 3.2 Walk-Forward & Ranking Rules
1. **120-Bar Minimum:** `eval_bars.len() >= 120` is required for any interval to participate in optimization.
2. **Evidence Gate:** `MIN_PROMOTION_TRADES = 1`.
3. **Top-6 Selection (`rank_top_six_candidates`):**
   - Qualifies candidates with `total_trades >= 3`, `win_rate >= 80.0%`, `total_return_pct > 0.0%`.
   - Ranks by qualification → `win_rate` (desc) → `total_return_pct` (desc), keeping the **top 6**.

---

## 4. Live Execution, Risk & JEPA/AI Blueprint

- **Capital & Leverage:** `$100.00` USD starting balance, **`1.0x` zero leverage**, `0.001` fractional lot step, `~98%` cash allocation per trade.
- **Position Limit:** `MAX_CONCURRENT_POSITIONS = 1` across all 6 `active_symbols`.
- **Entry Gate:** `BUY` signals are vetoed if AI stance is `SELL` or JEPA predicts `BEARISH` with `confidence >= 55%`.
- **Exit Gate:**
  - **Hard Exits (`STOP_LOSS`, `TRAILING_STOP`):** Executed immediately, never overridden.
  - **Soft Exits (`TAKE_PROFIT`, `OPEN_CROSSED_GRID_DOWN`):** Held to extend profit take if JEPA is `BULLISH` (`confidence >= 60%`) or AI is `BUY` (and JEPA != `BEARISH`), arming `trailing_armed = true` and updating `peak_price`.

---

## 5. Desktop UI Blueprint (`app/`)

- **Sidebar (`chrome.rs`):**
  - **Watchlist:** Synced to the exact 6 `active_symbols` from `trading_system.json`.
  - **Backtest Results & Winning Strats:** Displays each of the 6 symbols with its promoted `★ <interval>`, net PnL, return %, win rate, profit factor, and trade count. Clicking opens `BacktestPaneState` on that exact `Timeframe`.
- **Bottom Status Strip:** Shows active Fetch/Backtest/JEPA progress only when active.
- **Strategy Lab (`strategy_view.rs`):** Displays `sweep_results` (Top-6) and manual controls for discovery, backtest, and AI/JEPA inspection.

---

## 6. Operations & Verification Manual

```sh
# 1. Format & lint
cargo fmt --all -- --check
cargo clippy --workspace --all-targets

# 2. Full test suite
cargo test --workspace

# 3. Release build & deploy (macOS)
cargo build --release -p us-qfex-trader
pkill -x us-qfex-trader || true
cp -f target/release/us-qfex-trader "/Applications/US-QFEX Alpha Momentum Trader.app/Contents/MacOS/us-qfex-trader"
open -a "/Applications/US-QFEX Alpha Momentum Trader.app"
```
