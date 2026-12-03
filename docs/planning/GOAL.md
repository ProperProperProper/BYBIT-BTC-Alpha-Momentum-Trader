# Goal: ASX-Alpha-Momentum-Trader

An automated, strategy-driven, and quantitative trading platform and autonomous execution engine in pure Rust for Australian Securities Exchange (ASX) equities and ETFs. 

Designed specifically to capture excess alpha by decoupling from the broad index "Iron Ore Trap" and focusing dynamically on high-conviction compounders and financial leaders passing an uncompromising **$\ge 80\%$ Win Rate threshold** (`AU.CSL`, `AU.MQG`, `AU.WBC`). All symbols under 80% Win Rate have been permanently pruned and removed. Combines high-performance native GPU charting (wgpu/Metal) with automated algorithmic trading (DRBT-Grid), AI-assisted hyperparameter optimization, Sydney session (AEST/AEDT) lifecycle automation, weekly session grouping respecting public holidays and early closes, single-position-per-symbol portfolio constraints, and Apple Silicon thermal management. Testing starting balance for each symbol tested is **$66,000 AUD** ($198,000 AUD total basket; 100% AUD denominated).

## Investment Thesis: Escaping the "Iron Ore Trap"
See full thesis in [`docs/ASX_ALPHA_MOMENTUM_THESIS.md`](ASX_ALPHA_MOMENTUM_THESIS.md) / [`docs/planning/asx_alpha_stock_selection_rationale.md`](planning/asx_alpha_stock_selection_rationale.md):
- **Active $\ge 80\%$ Win Rate Holdings**: CSL Limited (`AU.CSL` - 83.3% WR), Macquarie Group (`AU.MQG` - 88.9% WR), Westpac Banking Corp (`AU.WBC` - 100.0% WR).
- **Pruned / Excluded (< 80% Win Rate)**: Pro Medicus (`AU.PME` - 76.9%), Commonwealth Bank (`AU.CBA` - 77.8%), Bank of Queensland (`AU.BOQ` - 66.7%), ANZ (`AU.ANZ` - 56.2%), National Australia Bank (`AU.NAB` - 54.5%), Bendigo & Adelaide Bank (`AU.BEN` - 46.7%), WiseTech (`AU.WTC` - 60.0%).
- **Benchmark / Comparison**: Vanguard Australian Shares Index ETF (`VAS`) and BetaShares Australia 200 ETF (`A200`).
- **Target Performance**: Systematic momentum capture on non-mining quality leaders outperforming broad cyclical mining drag.

## Security Hardening Mandates
1. **Isolated & Dedicated Feeds**: The application routes data cleanly through native ASX data pipelines and paper execution engines.
2. **Watchlist-Only Feeds**: Market data, history, quotes, and streaming are strictly confined to instruments in the active watchlist.
3. **Loopback-Only Networking**: External non-loopback connections are blocked by the security firewall.
4. **No Third-Party Logins**: Zero unauthorized broker login handlers.
5. **No Email / Webhooks**: Zero email dispatching and zero webhooks. Notifications are 100% desktop/in-app toasts.
6. **No SSH / FTP**: Remote management and file transfer protocols are strictly forbidden.
7. **No Auto-Updater / Telemetry**: Auto-updater (Sparkle) and update commands are completely removed.
8. **No Secrets in Repo**: Authentication is handled locally; zero credentials committed.

## Architecture
- **Pure Rust Stack**: Native wgpu GPU rendering, egui immediate-mode UI, tokio async engine, rusqlite local storage.
- **Dedicated Crate**: `crates/data` implements `AsxClient` with built-in loopback and watchlist verification.
- **Market Data Router**: `crates/data` feeds all quotes and history directly.
- **Strategy & AI Engine**: `crates/strategy` provides quantitative optimization, multi-core cooling governor, grid search, and paper execution.
- **In-App Notifications**: On-screen animated toasts deliver private notifications.

## Completed Milestones
- [x] Command line, docking workspace, saved layouts, layout deletion, rebindable hotkeys.
- [x] wgpu GPU charts: candles/bars/line/area, 1m–1M, drawings, 151 indicators.
- [x] ASX Data integration (`crates/data`).
- [x] Loopback firewall with SSH/FTP/SMTP/webhook rejection.
- [x] Watchlist-only data feed enforcement.
- [x] Complete removal of auto-updater and telemetry.
- [x] Pre-push security verification and GitHub repository rename to `ASX-Alpha-Momentum-Trader`.
- [x] AI Quantitative Bot & Strategy Lab pane (`PaneKind::Strategy`, code `AI`).
- [x] Dedicated Backtest Runner chart (`PaneKind::Backtest`, code `BT`) separated completely from standard watchlist chart (`GP`).
- [x] Real & paper executed order fills rendered on standard watchlist chart (`B` green / `S` red badges, hover cards, price level ticks).
- [x] Apple Silicon multi-core thermal management distributing workload across all E-cores with background QoS.
- [x] Full state persistence for saved layouts, workspace dock states, and demo accounts.
- [x] **Custom Daily Candle Architecture**:
  - Aggregates strictly from first candle (10:00 AM Sydney) to second-last candle (15:00 PM Sydney).
  - Ignores last hour candle (16:00 PM Sydney / closing auction) eliminating 20-minute reporting auction lag.
  - Groups candles by Sydney trading calendar; blanks weekends and official ASX public holidays.
  - **Deliberate Exclusion of Delayed Data**: Due to 20-minute delays, closing auction prints arrive post-session and were never available for placing orders; Friday close candle is NEVER absorbed by delayed prints, and next day NEVER absorbs it. Both are deliberately excluded.
- [x] **Weekly Session Grouping**: Sessions are grouped into weekly blocks respecting official ASX holidays and early closes.
- [x] **Candle-Close Execution**: Buys on signal candle close and sells on exit trigger candle close with entry/exit prices and PnL % displayed.
