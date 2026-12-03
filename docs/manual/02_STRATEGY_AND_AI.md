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
