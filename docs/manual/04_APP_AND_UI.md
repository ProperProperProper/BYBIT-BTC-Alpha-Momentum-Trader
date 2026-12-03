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
