//! Dedicated Backtest Chart view for visualising winning quant strategy parameters and backtest trades.
//! Isolated completely from the standard watchlist charts.

use egui::{Color32, Rect, RichText, Stroke, Ui, UiBuilder, pos2, vec2};
use tr_core::Timeframe;
use tr_strategy::BacktestResult;

use crate::action::Action;
use crate::chart_view::ChartState;
use crate::dock::PaneId;
use crate::theme::{amber, down, dp, mono, muted, text, ui_font, up};
use crate::worker::Worker;

pub struct BacktestPaneState {
    pub symbol: String,
    pub interval: usize,
    pub tf: Timeframe,
    #[allow(dead_code)]
    pub result: Option<BacktestResult>,
    pub chart: ChartState,
    pub status: String,
}

impl BacktestPaneState {
    pub fn new(id: PaneId, symbol: &str, tf: Timeframe) -> Self {
        let sec = tr_data::security(symbol);
        let key = sec.key();
        let (stats_iv, return_pct, _wr, _pf, _trades, _cum_pnl) = tr_strategy::symbol_promoted_stats(&sec.ticker);
        let tf = if tf == Timeframe::CustomDaily { tr_strategy::strategy_timeframe(stats_iv) } else { tf };
        let mut chart = ChartState::new(id, &key, tf);
        chart.is_backtest_chart = true;
        chart.show_strategy_markers = true;

        let interval = tr_strategy::normalize_strategy_interval(tf.minutes() as usize);
        let intv_str = tr_strategy::format_interval_label(interval);
        Self {
            symbol: key,
            interval,
            tf,
            result: None,
            chart,
            status: format!("Backtest loaded for {} (★ {} | {:+.1}%)", sec.ticker, intv_str, return_pct),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, rect: Rect, focused: bool, w: &Worker) -> Vec<Action> {
        let mut actions = Vec::new();
        // A promoted paper strategy is authoritative. Keep an open research
        // pane synchronized instead of leaving it pinned to its old interval.
        if let Some(promoted_tf) = crate::chart_view::active_strategy_timeframe(&self.symbol) {
            let promoted_interval = tr_strategy::normalize_strategy_interval(promoted_tf.minutes() as usize);
            if promoted_interval != self.interval {
                self.interval = promoted_interval;
                self.tf = promoted_tf;
                self.chart.set_timeframe(promoted_tf, w);
                let (_stats_iv, return_pct, _wr, _pf, _trades, _cum_pnl) =
                    tr_strategy::symbol_promoted_stats(&self.symbol);
                self.status = format!(
                    "Backtest synchronized to promoted {} (★ {} | {:+.1}%)",
                    self.symbol,
                    tr_strategy::format_interval_label(promoted_interval),
                    return_pct
                );
            }
        }
        let header_h = dp(32.0);
        let header_rect = Rect::from_min_size(rect.min, vec2(rect.width(), header_h));
        let chart_rect = Rect::from_min_size(
            pos2(rect.left(), rect.top() + header_h),
            vec2(rect.width(), (rect.height() - header_h).max(50.0)),
        );

        // Research Header Banner
        let p = ui.painter_at(header_rect);
        p.rect_filled(header_rect, 0.0, Color32::from_rgb(18, 24, 32));
        p.line_segment(
            [pos2(header_rect.left(), header_rect.bottom()), pos2(header_rect.right(), header_rect.bottom())],
            Stroke::new(1.0, amber()),
        );

        let mut header_ui = ui.new_child(UiBuilder::new().max_rect(header_rect).id_salt("backtest-header"));
        header_ui.horizontal_centered(|ui| {
            ui.add_space(dp(8.0));
            ui.label(RichText::new("🔬 BACKTEST RUNNER").font(mono(11.0)).strong().color(amber()));
            ui.label(RichText::new("·").color(muted()));
            let sec = tr_data::security(&self.symbol);
            ui.label(RichText::new(&sec.ticker).font(mono(11.5)).strong().color(text()));
            let direction = tr_strategy::load_symbol_strategy(&crate::worker::data_dir(), &sec.ticker)
                .ok()
                .map(|cfg| match cfg.params.direction {
                    tr_strategy::TradeDirection::Long => "LONG",
                    tr_strategy::TradeDirection::Short => "SHORT",
                })
                .unwrap_or("UNKNOWN");
            ui.label(RichText::new(direction).font(mono(11.0)).strong().color(if direction == "SHORT" {
                down()
            } else {
                up()
            }));
            let intv_str = tr_strategy::format_interval_label(self.interval);
            ui.label(RichText::new(format!("★ {}", intv_str)).font(mono(11.0)).color(up()));
            ui.label(RichText::new("·").color(muted()));
            let (_intv, return_pct, _wr, _pf, _trades, cum_pnl) = tr_strategy::symbol_promoted_stats(&sec.ticker);
            let pnl_signed = if cum_pnl >= 0.0 { format!("+${cum_pnl:.2}") } else { format!("-${:.2}", cum_pnl.abs()) };
            let pnl_col = if cum_pnl >= 0.0 { up() } else { down() };
            ui.label(
                RichText::new(format!("Cum PnL: {pnl_signed} ({return_pct:+.1}%)"))
                    .font(mono(11.0))
                    .strong()
                    .color(pnl_col),
            );
            ui.label(RichText::new("·").color(muted()));
            ui.label(RichText::new("Simulated Trades").font(mono(10.0)).color(amber())).on_hover_text(&self.status);

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(dp(6.0));
                if ui
                    .button(RichText::new("📊 Lab").font(ui_font(10.5)))
                    .on_hover_text("Open DRBT-Grid (Dynamic Range-Break Trend) Strategy Lab")
                    .clicked()
                {
                    actions.push(Action::Command("STRAT".into()));
                }
                if ui
                    .button(RichText::new("📈 Watchlist Chart").font(ui_font(10.5)).color(up()))
                    .on_hover_text("Open clean standard Watchlist chart")
                    .clicked()
                {
                    actions.push(Action::OpenChart(self.symbol.clone()));
                }
            });
        });

        // Dedicated backtest chart
        self.chart.show(ui, chart_rect, focused, w);

        actions
    }
}
