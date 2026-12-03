//! Quantitative trading bot, 1m-derived multi-interval research, and AI-assisted exit management.

use egui::{Color32, RichText, Stroke, Ui};
use tr_strategy::{
    BacktestResult, EntryMode, ExitMode, PaperTradingBot, PromotionGate, STRATEGY_INTERVALS, StrategyParams,
    SymbolPaperConfig, evaluate_promotion_gate, format_interval_label, generate_ranked_proposals_with_history,
    normalize_strategy_interval, resolve_interval_bars, run_backtest, run_interval_sweep_with_hourly,
};

use crate::action::Action;
use crate::theme::{amber, down, dp, mono, muted, text, ui_font, up};

const INTERVALS_LABEL: &str = "4m, 7m, 9m, 14m, 19m, 29m, 44m, 59m, 6h";

pub type AgentReportResult = Result<tr_strategy::trading_agents::AgentReport, String>;
pub type AgentRxHandle = std::sync::Arc<std::sync::Mutex<Option<std::sync::mpsc::Receiver<AgentReportResult>>>>;

#[derive(Debug, Clone)]
pub struct StrategyPaneState {
    pub symbol: String,
    pub bot: PaperTradingBot,
    pub runner: tr_strategy::PaperTradingRunner,
    pub active_params: StrategyParams,
    pub active_interval: usize,
    pub sweep_results: Vec<BacktestResult>,
    pub ai_proposals: Vec<StrategyParams>,
    pub promotion_status: Option<PromotionGate>,
    pub available_symbols: Vec<String>,
    pub cull_report: Option<tr_strategy::PortfolioCullReport>,
    pub loaded_bars_count: usize,
    pub active_modal_alert: Option<tr_strategy::SignalAlert>,
    pub pending_modal_alerts: std::collections::VecDeque<tr_strategy::SignalAlert>,
    pub seen_alert_ids: std::collections::HashSet<String>,
    pub agent_report: Option<AgentReportResult>,
    pub agent_running: bool,
    pub agent_rx: AgentRxHandle,
    pub status_message: String,
    pub qfex_public_key: String,
    pub qfex_secret_key: String,
}

impl StrategyPaneState {
    pub fn new(symbol: &str) -> Self {
        let root = crate::worker::data_dir();
        seed_strategy_config(&root);
        let mut bot = PaperTradingBot::new(root.clone());
        bot.running = true;

        let active_symbol =
            if !symbol.trim().is_empty() { tr_data::to_qfex_symbol(symbol) } else { bot.active_symbol.clone() };

        // The process-wide runner starts with the app and is independent of this pane.
        let runner = paper_runner();
        runner.switch_symbol(&active_symbol);

        let available_symbols = tr_strategy::load_trading_system(&root)
            .map(|s| s.active_symbols)
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![active_symbol.clone()]);

        let strat = tr_strategy::load_symbol_strategy(&root, &active_symbol).unwrap_or_else(|_| SymbolPaperConfig {
            symbol: active_symbol.clone(),
            interval: STRATEGY_INTERVALS[0],
            mode: "PAPER".into(),
            params: StrategyParams::default(),
            run_id: "DEFAULT".into(),
            updated_at: String::new(),
        });

        // Run the baseline walk-forward sweep using only canonical 1m input.
        let bars_1m = load_real_history(&active_symbol, 10_000);
        let loaded_bars_count = bars_1m.len();
        let active_iv = normalize_strategy_interval(strat.interval);
        let intervals: Vec<usize> = STRATEGY_INTERVALS.to_vec();
        let sweep_results = run_interval_sweep_with_hourly(
            &active_symbol,
            &bars_1m,
            None,
            &intervals,
            &strat.params,
            tr_strategy::DEFAULT_TESTING_BALANCE,
        );

        let eval_sessions = (bars_1m.len() / 60).max(2);
        let promotion_status = sweep_results.first().map(|winner| {
            let baseline_res = run_backtest(
                &active_symbol,
                active_iv,
                &resolve_interval_bars(&bars_1m, None, active_iv),
                &strat.params,
                tr_strategy::DEFAULT_TESTING_BALANCE,
                0.95,
                2.0,
                0.0,
            );
            evaluate_promotion_gate(winner, &baseline_res, eval_sessions)
        });

        let ai_proposals = generate_ranked_proposals_with_history(
            &active_symbol,
            &bars_1m,
            None,
            active_iv,
            &strat.params,
            8,
            Some(&root),
        );

        Self {
            symbol: active_symbol.clone(),
            bot,
            runner,
            active_params: strat.params,
            active_interval: active_iv,
            sweep_results,
            ai_proposals,
            promotion_status,
            available_symbols,
            cull_report: None,
            loaded_bars_count,
            active_modal_alert: None,
            pending_modal_alerts: std::collections::VecDeque::new(),
            seen_alert_ids: std::collections::HashSet::new(),
            agent_report: None,
            agent_running: false,
            agent_rx: std::sync::Arc::new(std::sync::Mutex::new(None)),
            status_message: format!("AI Strategy Lab Active · {INTERVALS_LABEL} from QFEX 1m for {active_symbol}"),
            qfex_public_key: std::env::var("QFEX_API_KEY").unwrap_or_default(),
            qfex_secret_key: std::env::var("QFEX_API_SECRET").unwrap_or_default(),
        }
    }
}

/// App-wide autonomous paper runner. A pane may observe or control it, but closing every
/// Strategy pane never stops execution.
pub(crate) fn paper_runner() -> tr_strategy::PaperTradingRunner {
    static RUNNER: std::sync::OnceLock<tr_strategy::PaperTradingRunner> = std::sync::OnceLock::new();
    RUNNER
        .get_or_init(|| {
            let root = crate::worker::data_dir();
            seed_strategy_config(&root);
            tr_strategy::PaperTradingRunner::spawn(root, 2)
        })
        .clone()
}

fn seed_strategy_config(root: &std::path::Path) {
    const FILES: &[(&str, &str)] = &[
        ("trading_system.json", include_str!("../../trading_system.json")),
        ("strategies/US-MRNA/paper.json", include_str!("../../strategies/US-MRNA/paper.json")),
        ("strategies/US-NVDA/paper.json", include_str!("../../strategies/US-NVDA/paper.json")),
        ("strategies/US-MU/paper.json", include_str!("../../strategies/US-MU/paper.json")),
        ("strategies/US-SNDK/paper.json", include_str!("../../strategies/US-SNDK/paper.json")),
        ("strategies/US-APP/paper.json", include_str!("../../strategies/US-APP/paper.json")),
    ];
    for (relative, contents) in FILES {
        let path = root.join(relative);
        if path.exists() {
            continue;
        }
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            tracing::error!("Failed to create strategy config directory {}: {e}", parent.display());
            continue;
        }
        if let Err(e) = std::fs::write(&path, contents) {
            tracing::error!("Failed to seed strategy config {}: {e}", path.display());
        }
    }
    // Migrate older installs: these symbols are no longer eligible for QFEX paper trading.
    if let Ok(mut system) = tr_strategy::load_trading_system(root) {
        system.active_symbols.retain(|s| {
            let n = tr_data::to_qfex_symbol(s);
            n != "OMH-USD" && n != "ANT-USD"
        });
        if tr_data::to_qfex_symbol(&system.active_symbol) == "OMH-USD"
            || tr_data::to_qfex_symbol(&system.active_symbol) == "ANT-USD"
        {
            system.active_symbol = system.active_symbols.first().cloned().unwrap_or_else(|| "MRNA-USD".into());
        }
        system.minute_intervals = STRATEGY_INTERVALS.to_vec();
        let _ = tr_strategy::save_trading_system(root, &system);
    }
}

fn do_switch_symbol(state: &mut StrategyPaneState, sym: &str, actions: &mut Vec<Action>) {
    let qfex_sym = tr_data::to_qfex_symbol(sym);
    state.symbol = qfex_sym.clone();
    let _ = state.bot.switch_symbol(&qfex_sym);
    state.runner.switch_symbol(&qfex_sym);
    let root = crate::worker::data_dir();
    if let Ok(strat) = tr_strategy::load_symbol_strategy(&root, &qfex_sym) {
        state.active_params = strat.params;
        state.active_interval = normalize_strategy_interval(strat.interval);
    }
    let bars_1m = load_real_history(&qfex_sym, 1000);
    state.loaded_bars_count = bars_1m.len();
    let intervals: Vec<usize> = STRATEGY_INTERVALS.to_vec();
    let results = run_interval_sweep_with_hourly(
        &qfex_sym,
        &bars_1m,
        None,
        &intervals,
        &state.active_params,
        tr_strategy::DEFAULT_TESTING_BALANCE,
    );
    let eval_sessions = (bars_1m.len() / 60).max(2);

    if let Some(winner) = results.first() {
        let baseline_res = run_backtest(
            &qfex_sym,
            state.active_interval,
            &resolve_interval_bars(&bars_1m, None, state.active_interval),
            &state.active_params,
            tr_strategy::DEFAULT_TESTING_BALANCE,
            0.95,
            2.0,
            0.0,
        );
        state.promotion_status = Some(evaluate_promotion_gate(winner, &baseline_res, eval_sessions));
    }
    state.sweep_results = results;
    actions.push(Action::OpenChart(qfex_sym));
}

pub fn strategy_panel(ui: &mut Ui, state: &mut StrategyPaneState) -> Vec<Action> {
    let mut actions = Vec::new();

    // Synchronize state with background unattended paper runner
    let snap = state.runner.get_snapshot();
    state.bot.running = snap.running;
    state.bot.paper_balance = snap.paper_balance;
    state.bot.total_super_balance = snap.total_super_balance;
    state.bot.position_qty = snap.position_qty;
    state.bot.entry_price = snap.entry_price;
    state.bot.peak_price = snap.peak_price;
    state.bot.trailing_armed = snap.trailing_armed;
    state.bot.positions = snap.positions;
    state.bot.trade_history = snap.trade_history;
    state.bot.session_phase = snap.session_phase;
    let backtest_updated = snap.last_backtest_completed_ts != state.bot.last_backtest_completed_ts;
    state.bot.last_backtest_completed_ts = snap.last_backtest_completed_ts;
    state.bot.status_message = snap.status_message.clone();
    if !snap.top_six_candidates.is_empty() {
        let top_syms: Vec<String> = snap.top_six_candidates.iter().map(|r| r.symbol.clone()).collect();
        if state.sweep_results.is_empty() || backtest_updated || state.available_symbols != top_syms {
            state.sweep_results = snap.top_six_candidates.clone();
            state.available_symbols = top_syms.clone();
            actions.push(Action::SyncWatchlist(top_syms));
        }
    }

    egui::CollapsingHeader::new("QFEX API Credentials (24x7 Paper / Zero Leverage)")
        .default_open(!state.bot.qfex.has_credentials())
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Public Key:");
                ui.add(egui::TextEdit::singleline(&mut state.qfex_public_key).hint_text("qfex_pub_..."));
                ui.label("Secret Key:");
                ui.add(
                    egui::TextEdit::singleline(&mut state.qfex_secret_key)
                        .password(true)
                        .hint_text("HMAC secret (needed for signed API)"),
                );
                if ui.button("Apply Keys").clicked() {
                    state.bot.qfex.set_credentials(&state.qfex_public_key, &state.qfex_secret_key);
                    state.status_message = if state.bot.qfex.has_credentials() {
                        "QFEX API credentials applied".to_string()
                    } else {
                        "QFEX API credentials cleared".to_string()
                    };
                }
            });
        });

    // Queue all unseen alerts from recent_alerts (and last_alert) so no BUY/SELL signal is dropped
    for alert in &snap.recent_alerts {
        if state.seen_alert_ids.insert(alert.id.clone()) {
            state.pending_modal_alerts.push_back(alert.clone());
        }
    }
    if let Some(new_alert) = &snap.last_alert
        && state.seen_alert_ids.insert(new_alert.id.clone())
    {
        state.pending_modal_alerts.push_back(new_alert.clone());
    }
    if state.active_modal_alert.is_none() {
        state.active_modal_alert = state.pending_modal_alerts.pop_front();
    }
    if let Ok(mut guard) = state.agent_rx.lock()
        && let Some(rx) = guard.as_ref()
        && let Ok(res) = rx.try_recv()
    {
        state.agent_report = Some(res);
        state.agent_running = false;
        *guard = None;
    }
    state.bot.last_alert = snap.last_alert;
    state.bot.recent_alerts = snap.recent_alerts;
    if !snap.status_message.is_empty() && snap.status_message != "Initialized" {
        state.status_message = snap.status_message;
    }

    // Hands-free continuous live updates: request repaint every 1000ms
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));

    let filtered_symbols = state.available_symbols.clone();

    egui::ScrollArea::vertical().show(ui, |ui| {
        // --- 1. Header & Active Bot Status ---
        ui.horizontal(|ui| {
            ui.label(RichText::new("DRBT-GRID · US-QFEX ALPHA MOMENTUM LAB").font(ui_font(13.0)).strong().color(amber()));
            ui.add_space(dp(12.0));

            let (badge_text, badge_color) = if state.bot.running {
                (format!("● 24x7 QFEX PAPER RUNNING · {}m · Ticks: {}", state.active_interval, snap.tick_count), up())
            } else {
                ("○ BOT STOPPED (Unattended Paused)".into(), muted())
            };
            ui.label(RichText::new(badge_text).font(mono(11.0)).color(badge_color));

            ui.add_space(dp(8.0));
            ui.label(RichText::new("·").color(muted()));
            ui.add_space(dp(8.0));

            let now_ts = chrono::Utc::now().timestamp();
            let phase = tr_strategy::get_market_session_phase(now_ts);
            let et_clock = tr_strategy::utc_to_us_eastern(now_ts)
                .map(|et| et.format("%H:%M:%S ET").to_string())
                .unwrap_or_else(|| "--:--:-- ET".into());

            let (phase_badge, phase_color) = match phase {
                tr_strategy::MarketSessionPhase::IdleOffSession => ("🌙 IDLE (OFF-SESSION)", muted()),
                tr_strategy::MarketSessionPhase::WakingPreSession => ("🌅 WAKING UP (PRE-SESSION)", amber()),
                tr_strategy::MarketSessionPhase::OpenSessionActive => ("⚡ 24x7 QFEX SESSION (ACTIVE)", up()),
                tr_strategy::MarketSessionPhase::PostSessionWindDown => ("🌆 POST-SESSION (WIND-DOWN)", Color32::from_rgb(140, 180, 255)),
            };

            ui.label(RichText::new(format!("{} · {}", phase_badge, et_clock)).font(mono(11.0)).color(phase_color))
                .on_hover_text(phase.description());

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.bot.running {
                    if ui.button(RichText::new("⏹ STOP UNATTENDED BOT").color(down())).clicked() {
                        state.runner.stop();
                        state.bot.stop();
                        state.status_message = "Autonomous paper bot paused".to_string();
                    }
                } else {
                    if ui.button(RichText::new("▶ START UNATTENDED BOT").color(up())).clicked() {
                        state.runner.start();
                        state.bot.start();
                        state.status_message = format!("Autonomous 24x7 QFEX bot running on {}", state.symbol);
                    }
                }
                let agent_btn = if state.agent_running { "⏳ AI AGENTS..." } else { "🤖 AI AGENTS" };
                let manual_trigger = ui
                    .add_enabled(!state.agent_running, egui::Button::new(RichText::new(agent_btn).color(amber())))
                    .clicked();
                // AI agents are never triggered by fetches, candles, or backtests.
                // They are invoked only from the BUY/SELL signal decision path (or manual click).
                if manual_trigger {
                    state.agent_running = true;
                    state.agent_report = None;
                    let sym = state.symbol.clone();
                    let pos_str = state
                        .bot
                        .positions
                        .get(&sym)
                        .map(|p| {
                            format!(
                                "Open Position: qty={:.3}, entry={:.2}, peak={:.2}, trailing_armed={}",
                                p.qty, p.entry_price, p.peak_price, p.trailing_armed
                            )
                        })
                        .unwrap_or_else(|| "Open Position: Flat".to_string());
                    let bars_1m = load_real_history(&sym, 1000);
                    let iv_label = format_interval_label(state.active_interval);
                    let agg = resolve_interval_bars(&bars_1m, None, state.active_interval);
                    let candles_summary = agg
                        .iter()
                        .rev()
                        .take(8)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|b| format!("O={:.2} H={:.2} L={:.2} C={:.2} V={:.0}", b.open, b.high, b.low, b.close, b.volume))
                        .collect::<Vec<_>>()
                        .join(" | ");
                    let jepa_dir = crate::worker::data_dir();
                    let jepa_str = tr_strategy::jepa::evaluate_jepa_with_dir(&agg, Some(&jepa_dir), &sym)
                        .map(|j| {
                            format!(
                                "JEPA Latent State: {} (score={:+.4}, surprise={:.4}, conf={:.0}%)",
                                j.direction,
                                j.predicted_return_score,
                                j.regime_surprise,
                                j.confidence * 100.0
                            )
                        })
                        .unwrap_or_else(|| "JEPA Latent State: insufficient bars".to_string());
                    let ctx_str = format!(
                        "Strategy: DRBT-Grid (Dynamic Range-Break Trend)\n\
                         Symbol: {} | Interval: {} | Session Phase: {:?} (24x7 QFEX Zero Leverage)\n\
                         Params: lookback={}, intervals={}, entry={:?}, exit={:?}, SL={:.1}%, TP={:.1}%, TrailAct={:.1}%, TrailStop={:.1}%\n\
                         {}\n\
                         Recent {} Candles (oldest->newest): {}\n\
                         {}\n\
                         Status: {}",
                        state.symbol,
                        iv_label,
                        state.bot.session_phase,
                        state.active_params.grid_lookback,
                        state.active_params.grid_intervals,
                        state.active_params.entry_mode,
                        state.active_params.exit_mode,
                        state.active_params.stop_loss_pct * 100.0,
                        state.active_params.take_profit_pct * 100.0,
                        state.active_params.trailing_activation_pct * 100.0,
                        state.active_params.trailing_stop_pct * 100.0,
                        jepa_str,
                        iv_label,
                        candles_summary,
                        pos_str,
                        state.status_message
                    );
                    let (tx, rx) = std::sync::mpsc::channel();
                    if let Ok(mut guard) = state.agent_rx.lock() {
                        *guard = Some(rx);
                    }
                    std::thread::spawn(move || {
                        tr_strategy::governor::apply_cooling_qos();
                        let dir = crate::worker::data_dir();
                        let res = tr_strategy::trading_agents::run_native_agents_with_dir(
                            &sym,
                            &ctx_str,
                            &Default::default(),
                            Some(&dir),
                        );
                        let _ = tx.send(res);
                    });
                }
            });
        });

        if let Some(res) = &state.agent_report {
            ui.add_space(dp(4.0));
            ui.group(|ui| {
                match res {
                    Ok(r) => {
                        ui.label(RichText::new(format!("🤖 AI AGENTS ({})", r.ticker)).font(mono(10.5)).strong().color(amber()));
                        ui.label(RichText::new(format!("Decision: {}", r.decision)).font(mono(10.5)).color(up()));
                        ui.collapsing("Details (Technical / Bull / Bear / Risk)", |ui| {
                            ui.label(RichText::new(format!("Technical: {}", r.technical)).font(mono(9.5)).color(text()));
                            ui.label(RichText::new(format!("Bull: {}", r.bull_case)).font(mono(9.5)).color(up()));
                            ui.label(RichText::new(format!("Bear: {}", r.bear_case)).font(mono(9.5)).color(down()));
                            ui.label(RichText::new(format!("Risk: {}", r.risk_review)).font(mono(9.5)).color(amber()));
                        });
                    }
                    Err(err) => {
                        ui.label(RichText::new(format!("🤖 AI AGENTS ERROR: {err}")).font(mono(10.0)).color(down()));
                    }
                }
            });
        } else if let Some((stance, decision, ts)) =
            tr_strategy::trading_agents::latest_agent_decision(&crate::worker::data_dir(), &state.symbol, 3600)
        {
            ui.add_space(dp(4.0));
            ui.group(|ui| {
                let col = match stance {
                    tr_strategy::trading_agents::AgentStance::Buy => up(),
                    tr_strategy::trading_agents::AgentStance::Sell => down(),
                    tr_strategy::trading_agents::AgentStance::Hold => amber(),
                };
                let age_min = ((chrono::Utc::now().timestamp() - ts).max(0)) / 60;
                ui.label(
                    RichText::new(format!("🤖 AI AGENTS CACHED ({} · {}m ago): {}", state.symbol, age_min, decision))
                        .font(mono(10.0))
                        .color(col),
                );
            });
        }

        ui.add_space(dp(4.0));
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("⏱ BACKTEST & OPTIMIZER:").font(mono(10.5)).strong().color(amber()));
                let now_ts = chrono::Utc::now().timestamp();
                let cycle_text = match state.bot.last_backtest_completed_ts {
                    Some(ts) => {
                        let elapsed = (now_ts - ts).max(0);
                        let rem = (3600 - elapsed).max(0);
                        format!("Last completed {}m ago · Next 60m cycle in {}m {:02}s", elapsed / 60, rem / 60, rem % 60)
                    }
                    None => "Pending initial sweep (runs every 60m after completion)".to_string(),
                };
                ui.label(RichText::new(cycle_text).font(mono(10.5)).color(text()));
                if ui.button("⚡ Run Backtest & Optimize").on_hover_text(INTERVALS_LABEL).clicked() {
                    state.status_message = format!("Running {INTERVALS_LABEL} backtest & optimization for {}...", state.symbol);
                    state.runner.trigger_backtest();
                }
                if ui.button("🌐 Fetch QFEX Symbols & Test All").on_hover_text("Fetch the authenticated QFEX single-stock universe, test every symbol, and retain the top six").clicked() {
                    state.status_message = "Fetching the QFEX single-stock universe and testing every symbol...".to_string();
                    state.runner.trigger_discover_universe();
                }
            });
            ui.label(RichText::new(format!(
                "Fetch: {} · Active Symbols: {} · Ingestion: {} · Cycle: {}",
                snap.fetch_status, snap.active_universe_count, snap.candle_ingestion_progress, snap.backtest_cycle_status
            )).font(mono(10.0)).color(text()));
            if !snap.top_six_candidates.is_empty() {
                let top_str: Vec<String> = snap
                    .top_six_candidates
                    .iter()
                    .map(|r| format!("{} ({} {:.1}% WR / {:+.2}%)", r.symbol, format_interval_label(r.interval), r.win_rate, r.total_return_pct))
                    .collect();
                ui.label(RichText::new(format!("Top-6 Candidates: {}", top_str.join(" · "))).font(mono(10.0)).color(up()));
            }
            ui.label(RichText::new(format!("Status: {}", state.bot.status_message)).font(mono(10.0)).color(muted()));
        });

        let fetch_active = snap.fetch_status.contains("Fetching")
            || snap.fetch_status.contains("Failed")
            || snap.candle_ingestion_progress.contains("Ingesting");
        let backtest_active = snap.backtest_cycle_status.contains("Running");
        let jepa_active = state.agent_running;
        if fetch_active || backtest_active || jepa_active {
            ui.add_space(dp(4.0));
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    if fetch_active {
                        ui.label(RichText::new(format!("📡 Fetch: {} · {}", snap.fetch_status, snap.candle_ingestion_progress)).font(mono(10.5)).color(amber()));
                    }
                    if backtest_active {
                        ui.label(RichText::new(format!("⚡ Backtest: {}", snap.backtest_cycle_status)).font(mono(10.5)).color(up()));
                    }
                    if jepa_active {
                        ui.label(RichText::new("🧠 JEPA / AI: Evaluating signal...").font(mono(10.5)).color(amber()));
                    }
                });
            });
        }

        ui.add_space(dp(6.0));
        ui.separator();
        ui.add_space(dp(6.0));

        // --- 2. Portfolio Symbol Selector & Live Metrics ---
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("QFEX US-Stock Watchlist (24x7 · 1.0x Zero Leverage · $100 USD):").font(ui_font(11.0)).color(muted()));
        });

        ui.add_space(dp(4.0));

        let mut to_switch: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Active Symbol:").font(ui_font(11.0)).color(muted()));

            egui::ComboBox::from_id_salt("md_symbol_selector")
                .selected_text(format!("🔍 {}", state.symbol))
                .width(160.0)
                .show_ui(ui, |ui| {
                    for sym in &filtered_symbols {
                        if ui.selectable_label(sym.eq_ignore_ascii_case(&state.symbol), sym).clicked() {
                            to_switch = Some(sym.clone());
                        }
                    }
                });

            ui.add_space(dp(6.0));
            for sym in filtered_symbols.iter().take(12) {
                let is_selected = sym.eq_ignore_ascii_case(&state.symbol);
                let has_pos = state.bot.has_open_position(sym);
                let label_text = if has_pos {
                    format!("🟢 {sym}")
                } else {
                    sym.clone()
                };
                let btn = egui::Button::new(RichText::new(label_text).font(mono(10.5)))
                    .fill(if is_selected { Color32::from_rgb(30, 60, 90) } else { Color32::TRANSPARENT })
                    .stroke(Stroke::new(1.0, if is_selected { amber() } else { Color32::from_gray(60) }));

                if ui.add(btn).clicked() {
                    to_switch = Some(sym.clone());
                }
            }
        });

        if let Some(sym) = to_switch {
            do_switch_symbol(state, &sym, &mut actions);
        }

        ui.add_space(dp(8.0));

        // Real-time execution stats card
        ui.horizontal(|ui| {
            metric_card(ui, "Paper Cash (USD)", &format!("${:.2} USD", state.bot.paper_balance), amber());
            let pos_str = if state.bot.position_qty > 0.0 {
                format!("{:.3} shs @ ${:.2}", state.bot.position_qty, state.bot.entry_price)
            } else {
                "Flat".into()
            };
            metric_card(ui, "Position", &pos_str, if state.bot.position_qty > 0.0 { up() } else { muted() });
            metric_card(ui, "Peak Price", &format!("${:.2}", state.bot.peak_price), text());
            let trailing_str = if state.bot.trailing_armed { "ARMED ⚡" } else { "Off" };
            metric_card(ui, "Trailing Stop", trailing_str, if state.bot.trailing_armed { up() } else { muted() });
            metric_card(ui, "Active Interval", &format_interval_label(state.active_interval), text());
        });

        if !state.status_message.is_empty() {
            ui.add_space(dp(4.0));
            ui.label(RichText::new(&state.status_message).font(mono(10.5)).color(amber()));
        }

        ui.add_space(dp(8.0));
        ui.separator();
        ui.add_space(dp(8.0));

        // --- 3. Active Strategy Parameters & Controls ---
        ui.label(RichText::new("STRATEGY PARAMETERS & RISK EXITS").font(ui_font(12.0)).strong());
        ui.add_space(dp(4.0));

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Grid Lookback:");
                    ui.add(egui::DragValue::new(&mut state.active_params.grid_lookback).range(5..=240));
                    ui.label("candles");
                });
                ui.horizontal(|ui| {
                    ui.label("Grid Levels:");
                    ui.add(egui::DragValue::new(&mut state.active_params.grid_intervals).range(2..=20));
                    ui.label("intervals");
                });
                ui.horizontal(|ui| {
                    ui.label("Entry Mode:");
                    egui::ComboBox::from_id_salt("entry_mode_cb")
                        .selected_text(format!("{:?}", state.active_params.entry_mode))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut state.active_params.entry_mode, EntryMode::AnyGridCross, "AnyGridCross");
                            ui.selectable_value(&mut state.active_params.entry_mode, EntryMode::TopBreakout, "TopBreakout");
                            ui.selectable_value(&mut state.active_params.entry_mode, EntryMode::UpperHalfCross, "UpperHalfCross");
                            ui.selectable_value(&mut state.active_params.entry_mode, EntryMode::LowerHalfCross, "LowerHalfCross");
                        });
                });
                ui.horizontal(|ui| {
                    ui.label("Exit Mode:");
                    egui::ComboBox::from_id_salt("exit_mode_cb")
                        .selected_text(format!("{:?}", state.active_params.exit_mode))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut state.active_params.exit_mode, ExitMode::AnyGridCrossDown, "AnyGridCrossDown");
                            ui.selectable_value(&mut state.active_params.exit_mode, ExitMode::TopBreakdown, "TopBreakdown");
                            ui.selectable_value(&mut state.active_params.exit_mode, ExitMode::BottomBreakdown, "BottomBreakdown");
                            ui.selectable_value(&mut state.active_params.exit_mode, ExitMode::LowerHalfBreakdown, "LowerHalfBreakdown");
                        });
                });
            });

            ui.add_space(dp(20.0));

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label("Stop Loss %:");
                    let mut sl = state.active_params.stop_loss_pct * 100.0;
                    if ui.add(egui::DragValue::new(&mut sl).range(0.2..=20.0).speed(0.2)).changed() {
                        state.active_params.stop_loss_pct = sl / 100.0;
                    }
                    ui.label("%");
                });
                ui.horizontal(|ui| {
                    ui.label("Take Profit %:");
                    let mut tp = state.active_params.take_profit_pct * 100.0;
                    if ui.add(egui::DragValue::new(&mut tp).range(0.2..=30.0).speed(0.2)).changed() {
                        state.active_params.take_profit_pct = tp / 100.0;
                    }
                    ui.label("%");
                });
                ui.horizontal(|ui| {
                    ui.label("Trailing Arm %:");
                    let mut ta = state.active_params.trailing_activation_pct * 100.0;
                    if ui.add(egui::DragValue::new(&mut ta).range(0.0..=15.0).speed(0.2)).changed() {
                        state.active_params.trailing_activation_pct = ta / 100.0;
                    }
                    ui.label("%");
                });
                ui.horizontal(|ui| {
                    ui.label("Trailing Stop %:");
                    let mut ts = state.active_params.trailing_stop_pct * 100.0;
                    if ui.add(egui::DragValue::new(&mut ts).range(0.0..=15.0).speed(0.2)).changed() {
                        state.active_params.trailing_stop_pct = ts / 100.0;
                    }
                    ui.label("%");
                });
            });

            ui.add_space(dp(20.0));

            ui.vertical(|ui| {
                if ui.button("💾 Save Strategy to Paper").clicked() {
                    let config = SymbolPaperConfig {
                        symbol: state.symbol.clone(),
                        interval: normalize_strategy_interval(state.active_interval),
                        mode: "PAPER".into(),
                        params: state.active_params.clone(),
                        run_id: format!("{}-MANUAL", state.symbol.replace('.', "-")),
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    };
                    if let Ok(()) = tr_strategy::save_symbol_strategy(&crate::worker::data_dir(), &config) {
                        state.status_message = format!("Strategy saved for {}", state.symbol);
                    }
                }
            });
        });

        ui.add_space(dp(10.0));
        ui.separator();
        ui.add_space(dp(8.0));

        // --- 4. Backtesting and configured aggregate walk-forward evaluation ---
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("RESEARCH ENGINE & 1m-DERIVED WALK-FORWARD EVALUATION").font(ui_font(12.0)).strong());
            ui.add_space(dp(12.0));

            if ui.button(RichText::new("🤖 RUN BOT BACKTEST & OPTIMIZATION").color(up()).strong()).on_hover_text(format!("Autonomous Bot: tests {INTERVALS_LABEL} from 1m data and auto-promotes winners with >=80% WR")).clicked() {
                let bars_1m = load_real_history(&state.symbol, 1000);
                state.loaded_bars_count = bars_1m.len();
                match state.bot.auto_optimize_and_promote(&state.symbol, &bars_1m) {
                    Ok(res) => {
                        state.active_params = state.bot.active_params.clone();
                        state.active_interval = normalize_strategy_interval(state.bot.active_interval);
                        state.sweep_results = vec![res.clone()];
                        let eval_sessions = (bars_1m.len() / 60).max(2);
                        state.promotion_status = Some(evaluate_promotion_gate(&res, &res, eval_sessions));
                        state.status_message = format!(
                            "✅ Bot QUALIFIED & PROMOTED {} ({}): Win Rate {:.1}%, Return {:+.2}%, Trades: {}, PF: {:.2}",
                            state.symbol, format_interval_label(state.active_interval), res.win_rate, res.total_return_pct, res.total_trades, res.profit_factor
                        );
                    }
                    Err(e) => {
                        state.status_message = format!("❌ Bot CULLED {}: {}", state.symbol, e);
                    }
                }
            }

            if ui.button(RichText::new("🧹 SWEEP & CULL UNIVERSE").color(amber()).strong()).on_hover_text(format!("Batch test all QFEX watchlist symbols across {INTERVALS_LABEL} against Alpha Strategy requirements")).clicked() {
                let mut history_map = std::collections::HashMap::new();
                for sym in &filtered_symbols {
                    history_map.insert(sym.clone(), load_real_history(sym, 1000));
                }
                let report = state.bot.sweep_and_cull_portfolio(&filtered_symbols, &history_map);
                let q_count = report.qualified.len();
                let c_count = report.culled.len();
                state.sweep_results = report.qualified.clone();
                state.available_symbols = report.qualified.iter().map(|r| r.symbol.clone()).collect();
                state.status_message = format!("🧹 Sweep Complete: {} QUALIFIED (>=80% WR), {} CULLED (<80% WR or unprofitable)", q_count, c_count);
                state.cull_report = Some(report);
            }

            if ui.button(RichText::new("⚡ RUN WALK-FORWARD EVALUATION").color(amber())).on_hover_text(INTERVALS_LABEL).clicked() {
                let bars_1m = load_real_history(&state.symbol, 1000);
                state.loaded_bars_count = bars_1m.len();
                let intervals: Vec<usize> = STRATEGY_INTERVALS.to_vec();
                let results = run_interval_sweep_with_hourly(&state.symbol, &bars_1m, None, &intervals, &state.active_params, tr_strategy::DEFAULT_TESTING_BALANCE);
                let eval_sessions = (bars_1m.len() / 60).max(2);

                if let Some(winner) = results.first() {
                    let baseline_res = run_backtest(
                        &state.symbol,
                        state.active_interval,
                        &resolve_interval_bars(&bars_1m, None, state.active_interval),
                        &state.active_params,
                        tr_strategy::DEFAULT_TESTING_BALANCE,
                        0.95,
                        2.0,
                        0.0,
                    );
                    state.promotion_status = Some(evaluate_promotion_gate(winner, &baseline_res, eval_sessions));
                }
                state.sweep_results = results;
                state.status_message = format!("{INTERVALS_LABEL} evaluation complete on {} canonical 1m bars for {}", state.loaded_bars_count, state.symbol);
            }

            if ui.button(RichText::new("🤖 AI PARAMETER PROPOSALS").color(up())).clicked() {
                let bars_1m = load_real_history(&state.symbol, 1000);
                let dir = crate::worker::data_dir();
                let candidates = generate_ranked_proposals_with_history(
                    &state.symbol,
                    &bars_1m,
                    None,
                    state.active_interval,
                    &state.active_params,
                    8,
                    Some(&dir),
                );
                state.ai_proposals = candidates;
                state.status_message = format!(
                    "Generated {} AI+JEPA seeded backtest-ranked parameter sets ({})",
                    state.ai_proposals.len(),
                    format_interval_label(state.active_interval)
                );
            }
        });

        // --- 4b. Universe Sweep & Culling Report ---
        if let Some(report) = &state.cull_report {
            ui.add_space(dp(6.0));
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("🧹 UNIVERSE CULLING REPORT").font(mono(11.0)).strong().color(amber()));
                    ui.label(RichText::new(format!("{} Qualified (>=80% WR) · {} Culled", report.qualified.len(), report.culled.len())).font(mono(10.5)).color(text()));
                });
                ui.add_space(dp(4.0));
                if !report.qualified.is_empty() {
                    ui.label(RichText::new("🟢 QUALIFIED INSTRUMENTS (Passed >=80% Win Rate & Alpha Requirements):").font(mono(10.5)).strong().color(up()));
                    for q in &report.qualified {
                        ui.label(RichText::new(format!("  • {:<9} ({}) | Return: {:>+6.2}% | Win Rate: {:>5.1}% | Trades: {:>2} | PF: {:>5.2}", q.symbol, format_interval_label(q.interval), q.total_return_pct, q.win_rate, q.total_trades, q.profit_factor)).font(mono(10.0)).color(up()));
                    }
                }
                if !report.culled.is_empty() {
                    ui.add_space(dp(4.0));
                    ui.label(RichText::new("🔴 CULLED INSTRUMENTS (Pruned from Active Trading):").font(mono(10.5)).strong().color(down()));
                    for (c_sym, reason, res) in report.culled.iter().take(12) {
                        ui.label(RichText::new(format!("  • {:<9} | {} | Return: {:>+6.2}% | Win Rate: {:>5.1}%", c_sym, reason, res.total_return_pct, res.win_rate)).font(mono(9.5)).color(down()));
                    }
                    if report.culled.len() > 12 {
                        ui.label(RichText::new(format!("    ... and {} more instruments culled", report.culled.len() - 12)).font(mono(9.0)).color(muted()));
                    }
                }
            });
        }

        // QFEX 24x7 Bar Coverage summary
        ui.add_space(dp(6.0));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("📊 QFEX 24x7 DATA COVERAGE:").font(mono(10.5)).strong().color(amber()));
            ui.label(RichText::new(format!(
                "{} 1m candles loaded for {} · Aggregated across {} (0.10% QFEX taker fee, $100 USD 1.0x zero leverage)",
                state.loaded_bars_count, state.symbol, INTERVALS_LABEL
            )).font(mono(10.0)).color(text()));
        });

        // Promotion Gate Card
        if let Some(gate) = &state.promotion_status {
            ui.add_space(dp(6.0));
            let color = if gate.allowed { up() } else { down() };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Evidence Gate:").font(mono(11.0)).color(color));
                ui.label(RichText::new(&gate.reason).font(mono(11.0)).color(text()));
                ui.label(RichText::new("· Auto-Switch: OFF").font(mono(11.0)).color(muted()));
                if gate.allowed
                    && ui.button(RichText::new("🚀 PROMOTE WINNER TO PAPER").color(up())).clicked() {
                        if state.bot.has_open_position(&state.symbol) {
                            state.status_message = format!("⚠️ Rejected: Cannot promote strategy while holding open position in {}", state.symbol);
                        } else if let Some(winner) = state.sweep_results.first() {
                            let _ = state.bot.promote_winner(&state.symbol, winner.interval, winner.params.clone());
                            state.runner.promote_winner(&state.symbol, winner.interval, winner.params.clone());
                            state.active_interval = normalize_strategy_interval(winner.interval);
                            state.active_params = winner.params.clone();
                            state.status_message = format!("Promoted {} winner into paper strategy for {}!", format_interval_label(state.active_interval), state.symbol);
                        }
                    }
            });
        }

        // Interval sweep results table
        if !state.sweep_results.is_empty() {
            ui.add_space(dp(6.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Interval").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Return %").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Cum PnL (USD)").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Win Rate").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Profit Factor").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Max DD %").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Trades").strong().color(muted()));
                ui.add_space(dp(16.0));
                ui.label(RichText::new("Sharpe").strong().color(muted()));
            });

            for (idx, r) in state.sweep_results.iter().enumerate() {
                let is_winner = idx == 0;
                let text_color = if is_winner { amber() } else { text() };
                let intv_str = format_interval_label(r.interval);
                ui.horizontal(|ui| {
                    let star = if is_winner { "★ " } else { "  " };
                    ui.label(RichText::new(format!("{star}{intv_str}")).font(mono(11.0)).color(text_color));
                    ui.add_space(dp(20.0));
                    let ret_color = if r.total_return_pct >= 0.0 { up() } else { down() };
                    ui.label(RichText::new(format!("{:+.2}%", r.total_return_pct)).font(mono(11.0)).color(ret_color));
                    ui.add_space(dp(16.0));
                    let cum_pnl = r.ending_equity - tr_strategy::DEFAULT_TESTING_BALANCE;
                    let pnl_color = if cum_pnl >= 0.0 { up() } else { down() };
                    ui.label(RichText::new(format!("{:+.2}", cum_pnl)).font(mono(11.0)).color(pnl_color));
                    ui.add_space(dp(16.0));
                    ui.label(RichText::new(format!("{:.1}%", r.win_rate)).font(mono(11.0)).color(text()));
                    ui.add_space(dp(20.0));
                    ui.label(RichText::new(format!("{:.2}", r.profit_factor)).font(mono(11.0)).color(text()));
                    ui.add_space(dp(24.0));
                    ui.label(RichText::new(format!("{:.2}%", r.max_drawdown)).font(mono(11.0)).color(down()));
                    ui.add_space(dp(24.0));
                    ui.label(RichText::new(format!("{}", r.total_trades)).font(mono(11.0)).color(text()));
                    ui.add_space(dp(20.0));
                    ui.label(RichText::new(format!("{:.2}", r.sharpe)).font(mono(11.0)).color(text()));

                    if ui.button("Apply").clicked() {
                        state.active_interval = normalize_strategy_interval(r.interval);
                        state.active_params = r.params.clone();
                        state.status_message = format!("Selected {} params", intv_str);
                    }
                    let tf = match r.interval {
                        1 => tr_core::Timeframe::M1,
                        2 => tr_core::Timeframe::M2,
                        3 => tr_core::Timeframe::M3,
                        4 => tr_core::Timeframe::M4,
                        5 => tr_core::Timeframe::M5,
                        6 => tr_core::Timeframe::M6,
                        7 => tr_core::Timeframe::M7,
                        8 => tr_core::Timeframe::M8,
                        9 => tr_core::Timeframe::M9,
                        60 => tr_core::Timeframe::H1,
                        _ => tr_core::Timeframe::M5,
                    };
                    if ui.button(RichText::new("Chart").color(up())).on_hover_text("View on chart with Buy/Sell markers").clicked() {
                        actions.push(Action::ShowStratChart(state.symbol.clone(), tf));
                    }
                });
            }
        }

        // AI proposals section
        if !state.ai_proposals.is_empty() {
            ui.add_space(dp(8.0));
            ui.label(RichText::new("AI-PROPOSED CANDIDATE PARAMETERS:").font(ui_font(11.0)).color(up()));
            for (i, p) in state.ai_proposals.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!(
                        "Proposal #{}: Lookback={}, Levels={}, Entry={:?}, Exit={:?}, TP={:.2}%, TrailArm={:.1}%",
                        i + 1, p.grid_lookback, p.grid_intervals, p.entry_mode, p.exit_mode, p.take_profit_pct * 100.0, p.trailing_activation_pct * 100.0
                    )).font(mono(10.5)));
                    if ui.button("Adopt").clicked() {
                        state.active_params = p.clone();
                        state.status_message = format!("Adopted AI Proposal #{}", i + 1);
                    }
                });
            }
        }

        // --- 5. Paper Order Execution & Audit History ---
        ui.add_space(dp(10.0));
        ui.separator();
        ui.add_space(dp(8.0));
        ui.label(RichText::new("PAPER TRADE EXECUTION LOG").font(ui_font(12.0)).strong());
        ui.add_space(dp(4.0));

        if state.bot.trade_history.is_empty() {
            ui.label(RichText::new("No executions yet. Start bot or run sweep to generate simulated trades.").color(muted()));
        } else {
            for trade in state.bot.trade_history.iter().rev().take(10) {
                ui.horizontal(|ui| {
                    let ret_color = if trade.net_pnl >= 0.0 { up() } else { down() };
                    ui.label(RichText::new(&trade.exit_time).font(mono(10.5)).color(muted()));
                    ui.label(RichText::new(&trade.reason).font(mono(10.5)).color(amber()));
                    ui.label(RichText::new(format!("Qty: {:.3} @ ${:.2} -> ${:.2}", trade.qty, trade.entry_price, trade.exit_price)).font(mono(10.5)));
                    ui.label(RichText::new(format!("PnL: ${:+.2} ({:+.2}%)", trade.net_pnl, trade.return_pct)).font(mono(10.5)).color(ret_color));
                });
            }
        }
    });

    // --- 6. Centered Modal Alert Dialog (Requires Clicking CLOSE) ---
    if let Some(alert) = state.active_modal_alert.clone() {
        tr_macos::bring_to_front();
        let is_buy = alert.alert_type == tr_strategy::SignalAlertType::Buy;
        let theme_color = if is_buy { up() } else { down() };
        let mut close_clicked = false;

        let screen_rect = ui.max_rect();
        ui.painter().rect_filled(screen_rect, 0.0, Color32::from_black_alpha(210));

        egui::Window::new("🚨 QFEX TRADING SIGNAL ALARM")
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .min_width(520.0)
            .frame(
                egui::Frame::window(ui.style())
                    .fill(Color32::from_rgb(15, 20, 26))
                    .stroke(Stroke::new(3.0, theme_color))
                    .inner_margin(dp(22.0)),
            )
            .show(ui.ctx(), |ui| {
                ui.vertical_centered(|ui| {
                    let badge = if is_buy { "🟢 BUY SIGNAL TRIGGERED" } else { "🔴 SELL SIGNAL TRIGGERED" };
                    ui.label(RichText::new(badge).font(ui_font(22.0)).strong().color(theme_color));
                    ui.label(RichText::new("QFEX 24x7 Paper · Zero Leverage (USD)").font(mono(11.5)).color(muted()));
                    ui.add_space(dp(12.0));
                    ui.separator();
                    ui.add_space(dp(12.0));

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Symbol:").font(ui_font(13.0)).color(muted()));
                        ui.label(RichText::new(&alert.symbol).font(mono(18.0)).strong().color(text()));
                        ui.add_space(dp(20.0));
                        ui.label(RichText::new("Execution Time:").font(ui_font(13.0)).color(muted()));
                        ui.label(RichText::new(&alert.time_str).font(mono(13.0)).color(amber()));
                    });

                    ui.add_space(dp(12.0));

                    // Big Price Callout Cards
                    ui.horizontal(|ui| {
                        ui.group(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("ENTRY PRICE").font(ui_font(11.0)).color(muted()));
                                ui.label(
                                    RichText::new(format!("${:.2} USD", alert.entry_price))
                                        .font(mono(24.0))
                                        .strong()
                                        .color(amber()),
                                );
                            });
                        });

                        if let Some(exit_p) = alert.exit_price {
                            ui.add_space(dp(12.0));
                            ui.group(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("EXIT PRICE").font(ui_font(11.0)).color(muted()));
                                    ui.label(
                                        RichText::new(format!("${:.2} USD", exit_p))
                                            .font(mono(24.0))
                                            .strong()
                                            .color(theme_color),
                                    );
                                });
                            });
                        }
                    });

                    if let (Some(pnl), Some(ret)) = (alert.pnl_aud, alert.return_pct) {
                        ui.add_space(dp(12.0));
                        let ret_color = if pnl >= 0.0 { up() } else { down() };
                        ui.label(
                            RichText::new(format!("Net Trade PnL: ${:+.2} USD ({:+.2}%)", pnl, ret))
                                .font(mono(17.0))
                                .strong()
                                .color(ret_color),
                        );
                    }

                    ui.add_space(dp(10.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Sized Quantity: {:.3} shares", alert.qty))
                                .font(mono(12.0))
                                .color(text()),
                        );
                        ui.label(RichText::new("·").color(muted()));
                        ui.label(
                            RichText::new(format!("Signal Trigger: {}", alert.reason)).font(mono(12.0)).color(muted()),
                        );
                    });

                    ui.add_space(dp(20.0));
                    ui.separator();
                    ui.add_space(dp(16.0));

                    let close_btn = egui::Button::new(
                        RichText::new("✕ ACKNOWLEDGE & CLOSE ALERT").font(ui_font(14.0)).strong().color(Color32::WHITE),
                    )
                    .fill(if is_buy { Color32::from_rgb(20, 110, 50) } else { Color32::from_rgb(140, 25, 25) })
                    .stroke(Stroke::new(2.0, theme_color))
                    .min_size(egui::vec2(320.0, 46.0));

                    if ui.add(close_btn).clicked() {
                        close_clicked = true;
                        tr_macos::stop_alarm();
                    }
                });
            });

        if close_clicked {
            state.active_modal_alert = None;
            tr_macos::stop_alarm();
        }
    }

    actions
}

fn metric_card(ui: &mut Ui, label: &str, value: &str, val_color: Color32) {
    ui.group(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(label).font(ui_font(10.0)).color(muted()));
            ui.label(RichText::new(value).font(mono(12.0)).strong().color(val_color));
        });
    });
}

fn load_real_history_tf(symbol: &str, tf: tr_core::Timeframe, count: usize) -> Vec<tr_core::Bar> {
    let p = crate::worker::data_dir().join("bars.sqlite3");
    let qfex_sym = tr_data::to_qfex_symbol(symbol);
    let us_ticker = tr_data::from_qfex_symbol(symbol);
    if let Ok(c) = tr_data::cache::BarCache::open(&p) {
        for key in [&qfex_sym, symbol, &us_ticker] {
            if let Ok(bars) = c.load(key, tf, count)
                && !bars.is_empty()
            {
                return bars;
            }
        }
    }
    Vec::new()
}

fn load_real_history(symbol: &str, count: usize) -> Vec<tr_core::Bar> {
    load_real_history_tf(symbol, tr_core::Timeframe::M1, count)
}
