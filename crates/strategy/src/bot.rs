use crate::backtest::run_backtest;
use crate::exits::RiskTracker;
use crate::grid::{evaluate_signals, get_market_session_phase, is_entry_allowed};
use crate::model::{
    BacktestResult, MarketSessionPhase, PaperPosition, SignalAlert, SignalAlertType, StrategyParams, SymbolPaperConfig,
    Trade,
};
use crate::optimizer::{aggregate_bars, generate_candidates};
use crate::storage::{load_symbol_strategy, load_trading_system, save_symbol_strategy, save_trading_system};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::path::PathBuf;
use tr_core::Bar;
use tr_data::{AsxClient, QfexClient};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PersistedPaperState {
    #[serde(default = "default_state_version")]
    version: u32,
    active_symbol: String,
    active_interval: usize,
    active_params: StrategyParams,
    running: bool,
    positions: HashMap<String, PaperPosition>,
    total_super_balance: f64,
    core_super_balance: f64,
    paper_balance: f64,
    last_trade: Option<Trade>,
    trade_history: Vec<Trade>,
    last_alert: Option<SignalAlert>,
    recent_alerts: Vec<SignalAlert>,
    last_traded_bar_time: HashMap<String, i64>,
    last_alerted_bar_time: HashMap<String, i64>,
    #[serde(default)]
    last_backtest_completed_ts: Option<i64>,
    status_message: String,
}

#[derive(Debug, Clone, Default)]
pub struct PaperChartState {
    pub positions: HashMap<String, PaperPosition>,
    pub alerts: Vec<SignalAlert>,
}

/// Reads the durable autonomous-paper fills used by standard watchlist charts.
pub fn load_paper_chart_state(root: &std::path::Path) -> Result<PaperChartState> {
    let path = root.join("paper_trader_state.json");
    if !path.exists() {
        return Ok(PaperChartState::default());
    }
    let state: PersistedPaperState = serde_json::from_slice(&std::fs::read(path)?)?;
    Ok(PaperChartState { positions: state.positions, alerts: state.recent_alerts })
}

fn default_state_version() -> u32 {
    1
}

/// Converts bars to custom daily candles via `tr_core::aggregate_custom_daily`.
fn bars_to_custom_daily(bars: &[Bar]) -> Vec<Bar> {
    tr_core::aggregate_custom_daily(bars)
}

/// Summary report produced when scanning and culling candidate instruments against Alpha Strategy rules.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PortfolioCullReport {
    pub qualified: Vec<BacktestResult>,
    pub culled: Vec<(String, String, BacktestResult)>,
}

/// Local paper-trading autonomous bot engine managing SIMULATE accounts.
/// Hard rule: Live paper trading can only have at most ONE position open per symbol.
#[derive(Debug, Clone)]
pub struct PaperTradingBot {
    pub client: AsxClient,
    pub qfex: QfexClient,
    pub config_root: PathBuf,
    pub active_symbol: String,
    pub active_interval: usize,
    pub active_params: StrategyParams,
    pub session_phase: MarketSessionPhase,
    pub running: bool,
    /// Active positions tracked per symbol. Invariant: At most ONE position per symbol.
    pub positions: HashMap<String, PaperPosition>,
    /// Total Super Balance ($200,000 starting base).
    pub total_super_balance: f64,
    /// Core Super Pooled Option allocation (mandatory 20% floor = $40,000).
    pub core_super_balance: f64,
    /// MemberDirect Cash Balance (80% ceiling = $160,000 starting cash).
    pub paper_balance: f64,
    pub last_trade: Option<Trade>,
    pub trade_history: Vec<Trade>,
    pub last_alert: Option<SignalAlert>,
    pub recent_alerts: Vec<SignalAlert>,
    /// Tracks the bar timestamp for which an entry trade/alert has already executed.
    /// Strictly enforces: ONLY ONE alert and ONE trade per new signal/bar. Never re-flags old bars.
    /// Last traded/alerted bar timestamps
    pub last_traded_bar_time: HashMap<String, i64>,
    pub last_alerted_bar_time: HashMap<String, i64>,
    /// Accumulated 1-minute candle history per symbol (seeded with 1,000 candles, appending new ones).
    pub candle_history: HashMap<String, Vec<Bar>>,
    /// Unix timestamp (seconds) when the last backtest/optimization completed (re-runs every 60 min).
    pub last_backtest_completed_ts: Option<i64>,
    pub status_message: String,
    // Active symbol convenience projections for UI:
    pub position_qty: f64,
    pub entry_price: f64,
    pub peak_price: f64,
    pub trailing_armed: bool,
}

impl PaperTradingBot {
    const MAX_RECENT_ALERTS: usize = 500;

    pub fn new(client: AsxClient, config_root: PathBuf) -> Self {
        let mut bot = Self {
            client,
            qfex: QfexClient::new(),
            config_root,
            active_symbol: "NVDA-USD".to_string(),
            active_interval: 360,
            active_params: StrategyParams::default(),
            session_phase: MarketSessionPhase::IdleOffSession,
            running: true,
            positions: HashMap::new(),
            position_qty: 0.0,
            entry_price: 0.0,
            peak_price: 0.0,
            trailing_armed: false,
            total_super_balance: tr_core::STARTING_SUPER_BALANCE_AUD, // $250,000 AUD total super balance
            core_super_balance: tr_core::STARTING_CORE_SUPER_AUD,     // $50,000 AUD (20% retained in core options)
            paper_balance: tr_core::STARTING_MEMBER_DIRECT_AUD,       // $200,000 AUD in MemberDirect cash account
            last_trade: None,
            trade_history: Vec::new(),
            last_alert: None,
            recent_alerts: Vec::new(),
            last_traded_bar_time: HashMap::new(),
            last_alerted_bar_time: HashMap::new(),
            candle_history: HashMap::new(),
            last_backtest_completed_ts: None,
            status_message: "Initialized".to_string(),
        };
        let _ = bot.reload_config();
        if let Err(e) = bot.restore_state() {
            tracing::warn!("Paper state restore failed; retaining configured defaults: {e:#}");
        }
        bot
    }

    /// Merges newly fetched candles into the accumulated `candle_history` for `symbol`,
    /// preserving all historical bars and appending/updating newer ones by timestamp.
    fn merge_candles(&mut self, symbol: &str, new_bars: Vec<Bar>) -> Vec<Bar> {
        let entry = self.candle_history.entry(symbol.to_string()).or_default();
        for bar in new_bars {
            if let Some(existing) = entry.iter_mut().find(|b| b.ts == bar.ts) {
                *existing = bar;
            } else {
                entry.push(bar);
            }
        }
        entry.sort_by_key(|b| b.ts);
        entry.clone()
    }

    fn state_path(&self) -> PathBuf {
        self.config_root.join("paper_trader_state.json")
    }

    fn record_alert(&mut self, alert: SignalAlert) {
        self.last_alert = Some(alert.clone());
        self.recent_alerts.push(alert);
        let excess = self.recent_alerts.len().saturating_sub(Self::MAX_RECENT_ALERTS);
        if excess > 0 {
            self.recent_alerts.drain(..excess);
        }
    }

    /// Atomically persists the complete local paper account. Android alerts are deliberately
    /// excluded from this transaction: execution never waits for notification delivery.
    pub fn persist_state(&self) -> Result<()> {
        std::fs::create_dir_all(&self.config_root)?;
        let state = PersistedPaperState {
            version: 1,
            active_symbol: self.active_symbol.clone(),
            active_interval: self.active_interval,
            active_params: self.active_params.clone(),
            running: self.running,
            positions: self.positions.clone(),
            total_super_balance: self.total_super_balance,
            core_super_balance: self.core_super_balance,
            paper_balance: self.paper_balance,
            last_trade: self.last_trade.clone(),
            trade_history: self.trade_history.clone(),
            last_alert: self.last_alert.clone(),
            recent_alerts: self.recent_alerts.clone(),
            last_traded_bar_time: self.last_traded_bar_time.clone(),
            last_alerted_bar_time: self.last_alerted_bar_time.clone(),
            last_backtest_completed_ts: self.last_backtest_completed_ts,
            status_message: self.status_message.clone(),
        };
        let path = self.state_path();
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(&state)?)?;
        std::fs::rename(&temporary, &path)?;
        Ok(())
    }

    fn restore_state(&mut self) -> Result<()> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(());
        }
        let state: PersistedPaperState = serde_json::from_slice(&std::fs::read(&path)?)?;
        if state.version != 1 {
            bail!("unsupported paper state version {}", state.version);
        }
        self.active_symbol = state.active_symbol;
        self.active_interval = state.active_interval.clamp(1, 1440);
        self.active_params = state.active_params;
        self.running = state.running;
        self.positions = state.positions;
        self.total_super_balance = state.total_super_balance;
        self.core_super_balance = state.core_super_balance;
        self.paper_balance = state.paper_balance;
        self.last_trade = state.last_trade;
        self.trade_history = state.trade_history;
        self.last_alert = state.last_alert;
        self.recent_alerts = state.recent_alerts;
        let excess = self.recent_alerts.len().saturating_sub(Self::MAX_RECENT_ALERTS);
        if excess > 0 {
            self.recent_alerts.drain(..excess);
        }
        self.last_traded_bar_time = state.last_traded_bar_time;
        self.last_alerted_bar_time = state.last_alerted_bar_time;
        self.last_backtest_completed_ts = state.last_backtest_completed_ts;
        self.status_message = state.status_message;
        self.sync_active_projections();
        Ok(())
    }

    /// Checks if a symbol currently has an active open position.
    /// Strictly enforces: at most ONE position open per symbol.
    pub fn has_open_position(&self, symbol: &str) -> bool {
        self.positions.get(symbol).map(|p| p.qty > 0.0).unwrap_or(false)
    }

    /// Returns a reference to the active position for a symbol if one exists.
    pub fn position_for(&self, symbol: &str) -> Option<&PaperPosition> {
        self.positions.get(symbol)
    }

    /// Syncs projection fields for the active symbol so UI metric cards render correctly.
    pub fn sync_active_projections(&mut self) {
        if let Some(pos) = self.positions.get(&self.active_symbol) {
            self.position_qty = pos.qty;
            self.entry_price = pos.entry_price;
            self.peak_price = pos.peak_price;
            self.trailing_armed = pos.trailing_armed;
        } else {
            self.position_qty = 0.0;
            self.entry_price = 0.0;
            self.peak_price = 0.0;
            self.trailing_armed = false;
        }
    }

    /// Reloads portfolio and active symbol strategy from disk.
    pub fn reload_config(&mut self) -> Result<()> {
        let sys = load_trading_system(&self.config_root)?;
        self.active_symbol = sys.active_symbol;
        let strat = load_symbol_strategy(&self.config_root, &self.active_symbol)?;
        self.active_interval = strat.interval.clamp(1, 1440);
        self.active_params = strat.params;
        self.sync_active_projections();
        let pos_str = if self.position_qty > 0.0 {
            format!("Open: {:.0} shs @ ${:.2}", self.position_qty, self.entry_price)
        } else {
            "Flat".to_string()
        };
        self.status_message = format!("Active: {} ({}m, {})", self.active_symbol, self.active_interval, pos_str);
        Ok(())
    }

    /// Switches the active trading symbol; each symbol independently maintains its own single position.
    pub fn switch_symbol(&mut self, new_symbol: &str) -> Result<()> {
        let clean = new_symbol.trim().trim_start_matches("AU.").trim_start_matches("US.");
        let ticker = clean.split_whitespace().next().unwrap_or(clean).to_uppercase();
        let normalized =
            if new_symbol.starts_with("US.") { format!("US.{}", ticker) } else { format!("AU.{}", ticker) };
        self.active_symbol = normalized.clone();

        // Update trading_system.json
        if let Ok(mut sys) = load_trading_system(&self.config_root) {
            sys.active_symbol = normalized.clone();
            if !sys.active_symbols.contains(&normalized) {
                sys.active_symbols.push(normalized.clone());
            }
            // Retain valid MemberDirect eligible instruments
            sys.active_symbols.retain(|s| {
                let clean = s.trim_start_matches("AU.").trim_start_matches("US.");
                tr_core::is_member_direct_eligible(clean) || s.starts_with("US.")
            });
            let _ = save_trading_system(&self.config_root, &sys);
        }

        // Load new symbol strategy or initialize default
        let strat = load_symbol_strategy(&self.config_root, &normalized).unwrap_or_else(|_| SymbolPaperConfig {
            symbol: normalized.clone(),
            interval: 360,
            mode: "SIMULATE".to_string(),
            params: StrategyParams::default(),
            run_id: format!("{}-INIT", normalized.replace('.', "-")),
            updated_at: chrono::Utc::now().to_rfc3339(),
        });
        self.active_interval = strat.interval.clamp(1, 1440);
        self.active_params = strat.params;

        self.sync_active_projections();
        let pos_str = if self.position_qty > 0.0 {
            format!("Open: {:.0} shs @ ${:.2}", self.position_qty, self.entry_price)
        } else {
            "Flat".to_string()
        };
        self.status_message = format!("Switched to {} ({}m, {})", self.active_symbol, self.active_interval, pos_str);
        self.persist_state()?;
        Ok(())
    }

    /// Promotes an optimized winner to active paper strategy; enforces flat check on target symbol.
    pub fn promote_winner(&mut self, symbol: &str, interval: usize, params: StrategyParams) -> Result<()> {
        if self.has_open_position(symbol) {
            bail!("HARD RULE: Cannot promote strategy for {} while holding an open position in it", symbol);
        }

        let config = SymbolPaperConfig {
            symbol: symbol.to_string(),
            interval: interval.clamp(1, 1440),
            mode: "SIMULATE".to_string(),
            params: params.clone(),
            run_id: format!("{}-SWEEP-{}", symbol.replace('.', "-"), chrono::Utc::now().format("%Y%m%d-%H%M%S")),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        save_symbol_strategy(&self.config_root, &config)?;

        if self.active_symbol.eq_ignore_ascii_case(symbol) {
            self.active_interval = config.interval;
            self.active_params = params;
            self.sync_active_projections();
            self.status_message = format!("Promoted new strategy for {} ({}m)", symbol, interval);
        }
        Ok(())
    }

    /// Executes a causal next-bar/candle-close backtest using AustralianSuper MemberDirect allocation & fees.
    pub fn run_backtest(&self, symbol: &str, bars: &[Bar], params: &StrategyParams) -> BacktestResult {
        let max_ratio = tr_core::max_allocation_ratio_for_ticker(symbol);
        let capital = self.total_super_balance * max_ratio;
        let cd_bars = bars_to_custom_daily(bars);
        let eval_bars = if cd_bars.is_empty() { bars } else { &cd_bars };
        run_backtest(symbol, self.active_interval, eval_bars, params, capital, 0.95, 2.0, 0.0)
    }

    /// Runs autonomous parameter optimization across candidate parameter sets with broadened 0.2% increments.
    pub fn run_optimization(
        &mut self,
        symbol: &str,
        bars: &[Bar],
        candidate_count: usize,
    ) -> Result<(StrategyParams, BacktestResult)> {
        let cd_bars = bars_to_custom_daily(bars);
        let eval_bars = if cd_bars.is_empty() { bars } else { &cd_bars };
        let max_ratio = tr_core::max_allocation_ratio_for_ticker(symbol);
        let capital = self.total_super_balance * max_ratio;

        let baseline_res =
            run_backtest(symbol, self.active_interval, eval_bars, &self.active_params, capital, 0.95, 2.0, 0.0);

        let count = candidate_count.max(8);
        let candidates = generate_candidates(count, &self.active_params);

        let mut best_params = self.active_params.clone();
        let mut best_result = baseline_res;

        for candidate in candidates {
            let res = run_backtest(symbol, self.active_interval, eval_bars, &candidate, capital, 0.95, 2.0, 0.0);

            if res.total_trades >= 3 {
                let qualifies = res.win_rate >= 80.0;
                let current_qualifies = best_result.win_rate >= 80.0;
                if (qualifies && !current_qualifies)
                    || (qualifies == current_qualifies && res.total_return_pct > best_result.total_return_pct)
                {
                    best_result = res;
                    best_params = candidate;
                }
            }
        }

        Ok((best_params, best_result))
    }

    /// Runs backtesting and optimization, evaluating against strict Alpha Strategy qualification requirements.
    /// If the symbol meets >=80% Win Rate, >=3 trades, and >0% net return, it is promoted and saved.
    /// If it fails to meet the qualification requirements, it is CULLED and pruned from active trading.
    pub fn auto_optimize_and_promote(&mut self, symbol: &str, bars: &[Bar]) -> Result<BacktestResult> {
        let (winning_params, result) = self.run_optimization(symbol, bars, 32)?;
        let qual = crate::optimizer::evaluate_alpha_strat_qualification(&result);

        if !qual.qualified {
            // Cull symbol from active portfolio in trading_system.json
            if let Ok(mut sys) = load_trading_system(&self.config_root) {
                sys.active_symbols.retain(|s| s != symbol);
                let _ = save_trading_system(&self.config_root, &sys);
            }
            self.status_message = format!(
                "❌ Bot CULLED {}: {} (WR: {:.1}%, Return {:+.2}%, PF: {:.2})",
                symbol, qual.reason, result.win_rate, result.total_return_pct, result.profit_factor
            );
            bail!("Symbol {} culled by Alpha Strategy qualification gate: {}", symbol, qual.reason);
        }

        self.promote_winner(symbol, self.active_interval, winning_params.clone())?;

        // Add to active symbols in trading_system.json if not present
        if let Ok(mut sys) = load_trading_system(&self.config_root) {
            if !sys.active_symbols.contains(&symbol.to_string()) {
                sys.active_symbols.push(symbol.to_string());
                let _ = save_trading_system(&self.config_root, &sys);
            }
        }

        let agg_bars = crate::optimizer::aggregate_bars(bars, self.active_interval);
        let jepa_tag = crate::jepa::evaluate_jepa(&agg_bars)
            .map(|j| format!(" | JEPA: {} ({:.0}%)", j.direction, j.confidence * 100.0))
            .unwrap_or_default();
        self.status_message = format!(
            "🤖 Bot auto-optimized {} [QUALIFIED]: Win Rate {:.1}%, Return {:+.2}%, PF {:.2} (TP: {:.1}%, SL: {:.1}%){}",
            symbol,
            result.win_rate,
            result.total_return_pct,
            result.profit_factor,
            winning_params.take_profit_pct * 100.0,
            winning_params.stop_loss_pct * 100.0,
            jepa_tag
        );
        Ok(result)
    }

    /// Evaluates candidate universe, splitting into qualified (>=80% WR) and culled (<80% WR or unprofitable) symbols.
    pub fn sweep_and_cull_portfolio(
        &mut self,
        symbols: &[String],
        history_bars: &HashMap<String, Vec<Bar>>,
    ) -> PortfolioCullReport {
        let mut report = PortfolioCullReport { qualified: Vec::new(), culled: Vec::new() };

        for sym in symbols {
            if let Some(bars) = history_bars.get(sym) {
                if bars.is_empty() {
                    continue;
                }
                match self.run_optimization(sym, bars, 32) {
                    Ok((winning_params, result)) => {
                        let qual = crate::optimizer::evaluate_alpha_strat_qualification(&result);
                        if qual.qualified {
                            let _ = self.promote_winner(sym, self.active_interval, winning_params);
                            report.qualified.push(result);
                        } else {
                            report.culled.push((sym.clone(), qual.reason, result));
                        }
                    }
                    Err(e) => {
                        let dummy_res = BacktestResult {
                            symbol: sym.clone(),
                            interval: self.active_interval,
                            params: StrategyParams::default(),
                            trades: Vec::new(),
                            total_return_pct: 0.0,
                            win_rate: 0.0,
                            profit_factor: 0.0,
                            max_drawdown: 0.0,
                            total_trades: 0,
                            sharpe: 0.0,
                            ending_equity: 0.0,
                        };
                        report.culled.push((sym.clone(), format!("Optimization failed: {e}"), dummy_res));
                    }
                }
            }
        }

        // Sync active_symbols in trading_system.json to strictly include qualified symbols
        if let Ok(mut sys) = load_trading_system(&self.config_root) {
            for q in &report.qualified {
                if !sys.active_symbols.contains(&q.symbol) {
                    sys.active_symbols.push(q.symbol.clone());
                }
            }
            for (c, _, _) in &report.culled {
                sys.active_symbols.retain(|s| s != c);
            }
            let _ = save_trading_system(&self.config_root, &sys);
        }

        report
    }

    /// Runs backtesting and optimization across symbols, returning all symbols that passed the qualification gate.
    pub fn run_portfolio_optimization(
        &mut self,
        symbols: &[String],
        history_bars: &HashMap<String, Vec<Bar>>,
    ) -> HashMap<String, BacktestResult> {
        let report = self.sweep_and_cull_portfolio(symbols, history_bars);
        report.qualified.into_iter().map(|r| (r.symbol.clone(), r)).collect()
    }

    /// Evaluates one step of the paper bot against latest market data and active positions.
    /// Strictly enforces: at most ONE position open per symbol.
    pub async fn tick(&mut self) -> Result<Option<String>> {
        if !self.running {
            return Ok(None);
        }

        let now_ts = chrono::Utc::now().timestamp();
        let phase = get_market_session_phase(now_ts);
        self.session_phase = phase;

        let syd_str = crate::grid::utc_to_sydney_time(now_ts)
            .map(|syd| syd.format("%H:%M:%S Sydney").to_string())
            .unwrap_or_else(|| "Sydney".into());

        // 1. Off-Session / Sleep Phase (17:00 to 09:00 Sydney time & weekends):
        // Completely idle and doing NOTHING outside open session.
        if phase == MarketSessionPhase::IdleOffSession {
            self.status_message = format!("🌙 IDLE (Off-Session) · {} · Sleeping until 09:00 Sydney", syd_str);
            return Ok(None);
        }

        // 2. Pre-Session Wakeup Phase (09:00 to 10:00 Sydney time - 1 hour before session open):
        // Wakes up, warms up quotes and calculates grid levels, flat position enforced (zero new entries).
        if phase == MarketSessionPhase::WakingPreSession {
            if let Ok(quote) = self.client.fetch_quote(&self.active_symbol).await {
                let hourly = self.client.fetch_hourly_history(&self.active_symbol, 5000).await.unwrap_or_default();
                let bars = if self.active_interval >= 360 {
                    let cd = bars_to_custom_daily(&hourly);
                    if cd.is_empty() {
                        let bars_1m =
                            self.client.fetch_1min_history(&self.active_symbol, 5000).await.unwrap_or_default();
                        bars_to_custom_daily(&bars_1m)
                    } else {
                        cd
                    }
                } else if self.active_interval >= 60 {
                    hourly
                } else {
                    let bars_1m = self.client.fetch_1min_history(&self.active_symbol, 5000).await.unwrap_or_default();
                    aggregate_bars(&bars_1m, self.active_interval)
                };
                let _ = evaluate_signals(&bars, &self.active_params);
                self.status_message = format!(
                    "🌅 WAKING UP (Pre-Session) · {} · Ready for 10:00 Sydney open (${:.2})",
                    syd_str, quote.last
                );
            } else {
                self.status_message = format!("🌅 WAKING UP (Pre-Session) · {} · Pre-market sync...", syd_str);
            }
            return Ok(None);
        }

        // 3. Post-Session Wind-Down (16:00 to 17:00 Sydney time - 1 hour after session close):
        // Market is closed. Positions ride overnight across daily sessions (no forced liquidation).
        if phase == MarketSessionPhase::PostSessionWindDown {
            let pos_count = self.positions.len();
            self.status_message = format!(
                "🌆 POST-SESSION (Wind-Down) · {} · Market closed; holding {} open swing positions",
                syd_str, pos_count
            );
            return Ok(None);
        }

        // 4. Regular Session Trading: Evaluate active symbol + watchlist symbols + any open positions.
        let mut symbols_to_check = vec![self.active_symbol.clone()];
        if let Ok(sys) = load_trading_system(&self.config_root) {
            for s in sys.active_symbols {
                if !symbols_to_check.contains(&s) {
                    symbols_to_check.push(s);
                }
            }
        }
        for sym in self.positions.keys() {
            if !symbols_to_check.contains(sym) {
                symbols_to_check.push(sym.clone());
            }
        }

        let mut executed_event = None;

        for sym in symbols_to_check {
            let current_price = match self.qfex.fetch_last_price(&sym).await {
                Ok(px) => px,
                Err(e) => {
                    if sym == self.active_symbol {
                        self.status_message = format!("QFEX quote error for {}: {e}", sym);
                    }
                    continue;
                }
            };
            if current_price <= 0.0 || current_price.is_nan() {
                continue;
            }

            let (strat_interval, strat_params) = if sym == self.active_symbol {
                (self.active_interval, self.active_params.clone())
            } else if let Ok(s) = load_symbol_strategy(&self.config_root, &sym) {
                (s.interval.clamp(1, 1440), s.params)
            } else {
                (360, StrategyParams::default())
            };

            let bars = if strat_interval >= 360 {
                let mut hourly = self.qfex.fetch_hourly_history(&sym, 5000).await.unwrap_or_default();
                if hourly.is_empty() {
                    hourly = self.client.fetch_hourly_history(&sym, 5000).await.unwrap_or_default();
                }
                let cd = bars_to_custom_daily(&hourly);
                if cd.is_empty() {
                    let bars_1m = self.client.fetch_1min_history(&sym, 5000).await.unwrap_or_default();
                    bars_to_custom_daily(&bars_1m)
                } else {
                    cd
                }
            } else if strat_interval >= 60 {
                let mut hourly = self.qfex.fetch_hourly_history(&sym, 5000).await.unwrap_or_default();
                if hourly.is_empty() {
                    hourly = self.client.fetch_hourly_history(&sym, 5000).await.unwrap_or_default();
                }
                hourly
            } else {
                let mut bars_1m = self.qfex.fetch_candles(&sym, "1m", 1000).await.unwrap_or_default();
                if bars_1m.is_empty() {
                    bars_1m = self.client.fetch_1min_history(&sym, 1000).await.unwrap_or_default();
                }
                let accumulated = self.merge_candles(&sym, bars_1m);
                aggregate_bars(&accumulated, strat_interval)
            };
            if bars.is_empty() {
                continue;
            }
            let signals = evaluate_signals(&bars, &strat_params);
            let latest_signal = signals.last();

            // A. Check exit if this symbol currently holds an open position
            if let Some(mut pos) = self.positions.get(&sym).cloned() {
                let mut risk_tracker = RiskTracker::new(sym.clone(), pos.entry_price, pos.qty, strat_params.clone());
                risk_tracker.peak_price = pos.peak_price.max(current_price);
                pos.peak_price = risk_tracker.peak_price;
                pos.trailing_armed = risk_tracker.is_trailing_armed();

                let mut exit_reason = None;

                // Check intrabar risk exits (take profit, stop loss, trailing stop)
                if let Some(r) = risk_tracker.evaluate_intrabar_exit(current_price) {
                    exit_reason = Some(r);
                }

                // Positions ride overnight / swing: do NOT forcibly close before end of session
                // Check candle open cross downward
                if exit_reason.is_none()
                    && let Some(sig) = latest_signal
                    && sig.close_signal
                {
                    exit_reason = Some("OPEN_CROSSED_GRID_DOWN");
                }

                if let Some(reason) = exit_reason {
                    // Liquidate position for sym
                    let exit_price = current_price * (1.0 - 0.0002);
                    let entry_notional = pos.entry_price * pos.qty;
                    let exit_notional = exit_price * pos.qty;
                    let entry_comm = tr_data::calculate_qfex_execution_fee(entry_notional, false);
                    let exit_comm = tr_data::calculate_qfex_execution_fee(exit_notional, false);
                    let costs = entry_comm + exit_comm;
                    let gross = (exit_price - pos.entry_price) * pos.qty;
                    let net = gross - costs;
                    self.paper_balance += pos.qty * exit_price - exit_comm;
                    let return_pct = if entry_notional > 0.0 { (net / entry_notional) * 100.0 } else { 0.0 };

                    let trade = Trade {
                        entry_time: pos.entry_time.clone(),
                        exit_time: chrono::Utc::now().to_rfc3339(),
                        entry_price: pos.entry_price,
                        exit_price,
                        qty: pos.qty,
                        gross_pnl: gross,
                        costs,
                        net_pnl: net,
                        return_pct,
                        reason: reason.to_string(),
                    };

                    self.positions.remove(&sym);
                    self.last_trade = Some(trade.clone());
                    self.trade_history.push(trade);

                    let alert = SignalAlert {
                        id: format!("ALERT-SELL-{}-{}", sym, chrono::Utc::now().timestamp_millis()),
                        timestamp: chrono::Utc::now().timestamp(),
                        time_str: syd_str.clone(),
                        symbol: sym.clone(),
                        alert_type: SignalAlertType::Sell,
                        entry_price: pos.entry_price,
                        exit_price: Some(exit_price),
                        qty: pos.qty,
                        pnl_aud: Some(net),
                        return_pct: Some(return_pct),
                        reason: reason.to_string(),
                    };
                    self.record_alert(alert.clone());

                    // Commit the executed order locally before any best-effort notification.
                    // Android delivery is informational only and can never approve or block it.
                    if let Err(e) = self.persist_state() {
                        tracing::error!("SELL executed but paper state persistence failed: {e:#}");
                    }
                    publish_remote_alert(&alert);

                    // Loud alarm sound sequence and modal center alert on macOS
                    let notif_title = format!("🚨 ASX SELL SIGNAL: {}", sym);
                    let notif_sub = "AustralianSuper MemberDirect · Custom Daily".to_string();
                    let notif_body = format!(
                        "ENTRY: ${:.2} -> EXIT: ${:.2} AUD | PnL: ${:+.2} ({:+.2}%) | {}",
                        pos.entry_price, exit_price, net, return_pct, reason
                    );
                    tr_macos::send_desktop_notification(&notif_title, &notif_sub, &notif_body, Some("Sosumi"));
                    let modal_body = format!(
                        "🔴 ASX SELL SIGNAL TRIGGERED\n\n• Symbol: {}\n• ENTRY PRICE: ${:.2} AUD\n• EXIT PRICE: ${:.2} AUD\n• Net PnL: ${:+.2} ({:+.2}%)\n• Reason: {}\n• Execution: AustralianSuper MemberDirect Custom Daily",
                        sym, pos.entry_price, exit_price, net, return_pct, reason
                    );
                    tr_macos::show_system_modal_alert(&notif_title, &modal_body, false);
                    tr_macos::play_loud_alarm_sequence(false);

                    let msg = format!(
                        "ORDER EXECUTED: SELL {} @ ${:.2} (Reason: {}, PnL: ${:.2}, MemberDirect: ${:.2})",
                        sym, exit_price, reason, net, costs
                    );
                    self.status_message = msg.clone();
                    executed_event = Some(msg);
                } else {
                    // Update peak price and trailing armed in positions map
                    self.positions.insert(sym.clone(), pos);
                }
            } else {
                // B. Handle Flat Position Entry:
                // HARD RULES:
                // 1. Only ONE position open per symbol.
                // 2. Maximum 4 concurrent symbol positions across entire portfolio.
                const MAX_CONCURRENT_POSITIONS: usize = 4;
                if self.positions.len() >= MAX_CONCURRENT_POSITIONS {
                    continue;
                }

                // Strictly enforce: ONLY ONE alert per new signal. Never flag old signals or re-enter on same bar.
                let bar_time = latest_signal.map(|s| s.bar_time).unwrap_or(0);
                let already_traded_bar = bar_time > 0 && self.last_traded_bar_time.get(&sym) == Some(&bar_time);

                let jepa_allows_entry = crate::jepa::evaluate_jepa_with_dir(&bars, Some(&self.config_root), &sym)
                    .map(|j| j.direction != "BEARISH")
                    .unwrap_or(true);

                if !self.has_open_position(&sym)
                    && !already_traded_bar
                    && let Some(sig) = latest_signal
                    && sig.long_signal
                    && is_entry_allowed(chrono::Utc::now().timestamp(), strat_params.open_delay_minutes)
                    && jepa_allows_entry
                {
                    let entry_price = current_price * (1.0 + 0.0002);
                    // AustralianSuper MemberDirect allocation rules ($200k in MemberDirect):
                    // - MemberDirect Cash Account (80% ceiling): $200,000 AUD
                    // - Total superannuation balance: $250,000 AUD ($50,000 core pooled floor)
                    // - Category A (Individual Shares S&P/ASX 300): Max 20% single stock cap ($50,000 AUD)
                    // - Category B (Pre-Approved ETFs): Up to 80% cap ($200,000 broad / $125,000 thematic)
                    // - Category C (Approved LICs): Max 20% single LIC cap ($50,000 AUD)
                    // - Minimum $400 AUD cash buffer maintained at all times ($199,600 investable)
                    let total_member_direct_equity =
                        self.paper_balance + self.positions.values().map(|p| p.qty * p.entry_price).sum::<f64>();
                    let total_super = self.core_super_balance + total_member_direct_equity;
                    let max_symbol_ratio = tr_core::max_allocation_ratio_for_ticker(&sym);
                    let max_allowed_notional = total_super * max_symbol_ratio;
                    let available_cash = (self.paper_balance - tr_core::MIN_CASH_BUFFER_AUD).max(0.0);
                    let spend = available_cash.min(max_allowed_notional);
                    let qty = (spend / entry_price).floor();

                    if qty > 0.0 {
                        let notional = qty * entry_price;
                        let fee = tr_data::calculate_qfex_execution_fee(notional, false);
                        self.paper_balance -= notional + fee;
                        let new_pos = PaperPosition {
                            symbol: sym.clone(),
                            qty,
                            entry_price,
                            entry_time: chrono::Utc::now().to_rfc3339(),
                            peak_price: entry_price,
                            trailing_armed: false,
                        };
                        self.positions.insert(sym.clone(), new_pos);

                        // Record bar time to guarantee single execution & single alert per bar
                        self.last_traded_bar_time.insert(sym.clone(), bar_time);
                        self.last_alerted_bar_time.insert(sym.clone(), bar_time);

                        let alert = SignalAlert {
                            id: format!("ALERT-BUY-{}-{}", sym, bar_time),
                            timestamp: chrono::Utc::now().timestamp(),
                            time_str: syd_str.clone(),
                            symbol: sym.clone(),
                            alert_type: SignalAlertType::Buy,
                            entry_price,
                            exit_price: None,
                            qty,
                            pnl_aud: None,
                            return_pct: None,
                            reason: sig.entry_mode.clone(),
                        };
                        self.record_alert(alert.clone());

                        // Commit the executed order locally before any best-effort notification.
                        // Android delivery is informational only and can never approve or block it.
                        if let Err(e) = self.persist_state() {
                            tracing::error!("BUY executed but paper state persistence failed: {e:#}");
                        }
                        publish_remote_alert(&alert);

                        // Loud alarm sound sequence and modal center alert on macOS
                        let notif_title = format!("🚨 ASX BUY SIGNAL: {}", sym);
                        let notif_sub = "AustralianSuper MemberDirect · Custom Daily".to_string();
                        let notif_body = format!(
                            "ENTRY PRICE: ${:.2} AUD | Qty: {:.0} shs | MemberDirect: ${:.2} AUD | {}",
                            entry_price, qty, notional, sig.entry_mode
                        );
                        tr_macos::send_desktop_notification(&notif_title, &notif_sub, &notif_body, Some("Hero"));
                        let modal_body = format!(
                            "🟢 ASX BUY SIGNAL TRIGGERED\n\n• Symbol: {}\n• ENTRY PRICE: ${:.2} AUD\n• Sized Quantity: {:.0} shares\n• Total Notional: ${:.2} AUD\n• Reason: {}\n• Execution: AustralianSuper MemberDirect Custom Daily",
                            sym, entry_price, qty, notional, sig.entry_mode
                        );
                        tr_macos::show_system_modal_alert(&notif_title, &modal_body, true);
                        tr_macos::play_loud_alarm_sequence(true);

                        let msg = format!(
                            "ORDER EXECUTED: BUY {} x {:.0} @ ${:.2} (Reason: {}, MemberDirect Fee: ${:.2})",
                            sym, qty, entry_price, sig.entry_mode, fee
                        );
                        self.status_message = msg.clone();
                        executed_event = Some(msg);
                    }
                }
            }
        }

        self.sync_active_projections();
        if let Err(e) = self.persist_state() {
            tracing::error!("Failed to persist paper state after tick: {e:#}");
        }
        Ok(executed_event)
    }

    pub fn start(&mut self) {
        self.running = true;
        self.status_message = format!("Bot running on {}", self.active_symbol);
        if let Err(e) = self.persist_state() {
            tracing::error!("Failed to persist paper bot start: {e:#}");
        }
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.status_message = "Bot stopped".to_string();
        if let Err(e) = self.persist_state() {
            tracing::error!("Failed to persist paper bot stop: {e:#}");
        }
    }
}

/// Dispatches real-time signal alert to the Android mobile app via free, ultra-low latency push (ntfy.sh)
/// Requires zero cloud subscription, zero domain name, and zero static IP configuration.
pub fn publish_remote_alert(alert: &SignalAlert) {
    let alert_json = match serde_json::to_string(alert) {
        Ok(j) => j,
        Err(e) => {
            tracing::warn!("Failed to serialize SignalAlert for remote mobile dispatch: {e}");
            return;
        }
    };

    let topic = std::env::var("ASX_ALERT_TOPIC").unwrap_or_else(|_| "asx_trade_alerts_stream_primary".to_string());
    let url = format!("https://ntfy.sh/{}", topic.trim());
    let alert_copy = alert.clone();

    std::thread::spawn(move || {
        let client = match reqwest::blocking::Client::builder().timeout(std::time::Duration::from_millis(4000)).build()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("Failed to create HTTP client for alert dispatch: {e}");
                return;
            }
        };

        let is_buy = matches!(alert_copy.alert_type, SignalAlertType::Buy);
        let title = if is_buy {
            format!("BUY SIGNAL: {}", alert_copy.symbol)
        } else {
            format!("SELL SIGNAL: {}", alert_copy.symbol)
        };
        let tags = if is_buy { "white_check_mark,bell" } else { "rotating_light,money_with_wings" };

        let res = client
            .post(&url)
            .header("Title", title)
            .header("Priority", "high")
            .header("Tags", tags)
            // This JSON is the message consumed by the Android app, not ntfy's
            // JSON publish-command format.  Sending it as application/json makes
            // ntfy try to interpret fields such as `id` and `symbol` itself.
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(alert_json)
            .send();

        match res {
            Ok(resp) => {
                if resp.status().is_success() {
                    tracing::info!(
                        "⚡ Remote alert for {} successfully published to Android stream ({})",
                        alert_copy.symbol,
                        topic
                    );
                } else {
                    tracing::warn!("Remote alert dispatch returned HTTP status {}", resp.status());
                }
            }
            Err(e) => {
                tracing::warn!("Failed to dispatch remote alert to {}: {e}", url);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_one_position_per_symbol_constraint() {
        let temp_dir =
            std::env::temp_dir().join(format!("tr_bot_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut bot = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        bot.active_symbol = "US.MRNA".to_string();

        assert!(!bot.has_open_position("US.MRNA"));
        assert!(!bot.has_open_position("US.NVDA"));
        assert_eq!(bot.position_qty, 0.0);

        // Open 1 position for MRNA
        bot.positions.insert(
            "US.MRNA".to_string(),
            PaperPosition {
                symbol: "US.MRNA".to_string(),
                qty: 100.0,
                entry_price: 25.50,
                entry_time: chrono::Utc::now().to_rfc3339(),
                peak_price: 25.50,
                trailing_armed: false,
            },
        );
        bot.sync_active_projections();

        assert!(bot.has_open_position("US.MRNA"));
        assert_eq!(bot.position_qty, 100.0);
        assert_eq!(bot.entry_price, 25.50);

        // Cannot promote MRNA while holding open position
        let promote_err = bot.promote_winner("US.MRNA", 5, StrategyParams::default());
        assert!(promote_err.is_err());
        assert!(promote_err.unwrap_err().to_string().contains("holding an open position"));

        // But NVDA is flat, so can promote or trade NVDA
        assert!(!bot.has_open_position("US.NVDA"));

        // Open 1 position for NVDA (independent position per symbol)
        bot.positions.insert(
            "US.NVDA".to_string(),
            PaperPosition {
                symbol: "US.NVDA".to_string(),
                qty: 50.0,
                entry_price: 135.00,
                entry_time: chrono::Utc::now().to_rfc3339(),
                peak_price: 135.00,
                trailing_armed: false,
            },
        );

        assert!(bot.has_open_position("US.MRNA"));
        assert!(bot.has_open_position("US.NVDA"));
        assert!(!bot.has_open_position("US.AAPL"));

        // Switch active symbol to NVDA: unblocked, projections sync to NVDA
        let _ = bot.switch_symbol("US.NVDA");
        assert_eq!(bot.active_symbol, "US.NVDA");
        assert_eq!(bot.position_qty, 50.0);
        assert_eq!(bot.entry_price, 135.00);

        // Switch active symbol to AAPL (flat): unblocked, projections sync to flat
        let _ = bot.switch_symbol("US.AAPL");
        assert_eq!(bot.active_symbol, "US.AAPL");
        assert_eq!(bot.position_qty, 0.0);
        assert_eq!(bot.entry_price, 0.0);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_paper_account_survives_restart() {
        let temp_dir = std::env::temp_dir()
            .join(format!("tr_bot_persistence_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let mut first = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        first.active_symbol = "AU.MQG".to_string();
        first.paper_balance = 149_321.55;
        first.positions.insert(
            "AU.MQG".to_string(),
            PaperPosition {
                symbol: "AU.MQG".to_string(),
                qty: 250.0,
                entry_price: 201.25,
                entry_time: "2026-11-30T00:00:00Z".to_string(),
                peak_price: 207.40,
                trailing_armed: true,
            },
        );
        first.last_traded_bar_time.insert("AU.MQG".to_string(), 1_796_016_600);
        first.last_alerted_bar_time.insert("AU.MQG".to_string(), 1_796_016_600);
        first.recent_alerts.push(SignalAlert {
            id: "ALERT-BUY-AU.MQG-1796016600".to_string(),
            timestamp: 1_796_016_600,
            time_str: "10:10:00 Sydney".to_string(),
            symbol: "AU.MQG".to_string(),
            alert_type: SignalAlertType::Buy,
            entry_price: 201.25,
            exit_price: None,
            qty: 250.0,
            pnl_aud: None,
            return_pct: None,
            reason: "test fill".to_string(),
        });
        first.stop();
        first.persist_state().unwrap();

        let restored = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        assert_eq!(restored.active_symbol, "AU.MQG");
        assert_eq!(restored.paper_balance, 149_321.55);
        assert_eq!(restored.positions["AU.MQG"].qty, 250.0);
        assert_eq!(restored.positions["AU.MQG"].peak_price, 207.40);
        assert_eq!(restored.last_traded_bar_time["AU.MQG"], 1_796_016_600);
        assert_eq!(restored.last_alerted_bar_time["AU.MQG"], 1_796_016_600);
        assert!(!restored.running);
        let chart_state = load_paper_chart_state(&temp_dir).unwrap();
        assert_eq!(chart_state.positions["AU.MQG"].qty, 250.0);
        assert_eq!(chart_state.alerts.len(), 1);
        assert_eq!(chart_state.alerts[0].symbol, "AU.MQG");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_persisted_alert_history_is_bounded() {
        let temp_dir = std::env::temp_dir()
            .join(format!("tr_bot_alert_bound_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let mut bot = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());

        for i in 0..(PaperTradingBot::MAX_RECENT_ALERTS + 25) {
            bot.record_alert(SignalAlert {
                id: format!("TEST-{i}"),
                timestamp: i as i64,
                time_str: String::new(),
                symbol: "AU.CSL".to_string(),
                alert_type: SignalAlertType::Buy,
                entry_price: 100.0,
                exit_price: None,
                qty: 1.0,
                pnl_aud: None,
                return_pct: None,
                reason: "history bound test".to_string(),
            });
        }
        bot.persist_state().unwrap();
        let restored = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        assert_eq!(restored.recent_alerts.len(), PaperTradingBot::MAX_RECENT_ALERTS);
        assert_eq!(restored.recent_alerts.first().unwrap().id, "TEST-25");
        assert_eq!(restored.recent_alerts.last().unwrap().id, "TEST-524");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_bot_run_backtest_and_optimization() {
        let temp_dir = std::env::temp_dir()
            .join(format!("tr_bot_opt_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut bot = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        bot.active_symbol = "AU.CSL".to_string();

        // Create synthetic custom daily bars
        let mut bars = Vec::new();
        let base_ts = 1767225600; // 2026-01-01
        for i in 0..100 {
            let px = 150.0 + (i as f64) * 0.5 + ((i % 5) as f64);
            bars.push(Bar {
                ts: base_ts + i * 86400,
                open: px,
                high: px + 2.0,
                low: px - 1.5,
                close: px + 1.0,
                volume: 50_000.0,
            });
        }

        // 1. Bot runs backtest directly
        let res = bot.run_backtest("AU.CSL", &bars, &bot.active_params);
        assert_eq!(res.symbol, "AU.CSL");

        // 2. Bot runs optimization
        let (_winning_params, opt_res) = bot.run_optimization("AU.CSL", &bars, 12).unwrap();
        assert_eq!(opt_res.symbol, "AU.CSL");

        // 3. Bot auto-optimizes and promotes
        let auto_res = bot.auto_optimize_and_promote("AU.CSL", &bars).unwrap();
        assert_eq!(auto_res.symbol, "AU.CSL");
        assert!(bot.status_message.contains("Bot auto-optimized AU.CSL"));
        assert_eq!(bot.active_params, auto_res.params);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_bot_culls_unqualified_symbol() {
        let temp_dir = std::env::temp_dir()
            .join(format!("tr_bot_cull_test_{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut bot = PaperTradingBot::new(AsxClient::default(), temp_dir.clone());
        bot.active_symbol = "AU.BHP".to_string();

        // Create declining / whipsaw bars causing trade losses or win rate < 80%
        let mut bars = Vec::new();
        let base_ts = 1767225600;
        let mut px = 45.0;
        for i in 0..100 {
            px -= 0.15;
            bars.push(Bar {
                ts: base_ts + i * 86400,
                open: px,
                high: px + 0.1,
                low: px - 0.4,
                close: px - 0.2,
                volume: 50_000.0,
            });
        }

        // Attempting to auto-optimize and promote should CULL the symbol
        let cull_res = bot.auto_optimize_and_promote("AU.BHP", &bars);
        assert!(cull_res.is_err(), "Unqualified symbol must be rejected/culled");
        let err_msg = cull_res.unwrap_err().to_string();
        assert!(err_msg.contains("culled by Alpha Strategy"), "Error should explain culling: {err_msg}");
        assert!(bot.status_message.contains("CULLED AU.BHP"));

        // Sweep and cull portfolio test
        let mut history_map = HashMap::new();
        history_map.insert("AU.BHP".to_string(), bars);
        let report = bot.sweep_and_cull_portfolio(&["AU.BHP".to_string()], &history_map);
        assert!(report.qualified.is_empty(), "Unqualified symbol must not qualify");
        assert_eq!(report.culled.len(), 1, "Unqualified symbol must be placed in culled list");
        assert_eq!(report.culled[0].0, "AU.BHP");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
