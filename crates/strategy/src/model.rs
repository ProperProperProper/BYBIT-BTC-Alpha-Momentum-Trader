use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EntryMode {
    #[default]
    AnyGridCross,
    TopBreakout,
    UpperHalfCross,
    LowerHalfCross,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExitMode {
    #[default]
    AnyGridCrossDown,
    TopBreakdown,
    BottomBreakdown,
    LowerHalfBreakdown,
}

/// Market session lifecycle phase:
/// - IdleOffSession: 17:00 ET to 08:30 ET (and weekends) -> Completely idle outside open session.
/// - WakingPreSession: 08:30 ET to 09:30 ET (1 hour before session open) -> Wakes up, pre-market quote/candle prep, flat.
/// - OpenSessionActive: 09:30 ET to 16:00 ET -> Active open session trading (with open delay if configured).
/// - PostSessionWindDown: 16:00 ET to 17:00 ET (1 hour after session close) -> Post-market settlement, closes open positions, idles at 17:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MarketSessionPhase {
    #[default]
    IdleOffSession,
    WakingPreSession,
    OpenSessionActive,
    PostSessionWindDown,
}

impl MarketSessionPhase {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::IdleOffSession => "🌙 IDLE (OFF-SESSION)",
            Self::WakingPreSession => "🌅 WAKING UP (PRE-SESSION)",
            Self::OpenSessionActive => "⚡ OPEN SESSION (ACTIVE)",
            Self::PostSessionWindDown => "🌆 POST-SESSION (WIND-DOWN)",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::IdleOffSession => {
                "Idle outside market hours (17:00–09:00 Sydney time / AEST & weekends). Sleeping; zero network/CPU load."
            }
            Self::WakingPreSession => {
                "Wakes 1 hour before session open (09:00–10:00 Sydney time / AEST). Ingesting pre-market quotes & calculating grid levels. Flat position enforced."
            }
            Self::OpenSessionActive => {
                "Regular ASX market session active (10:00–16:00 Sydney time / AEST). Full algorithmic execution & risk tracking."
            }
            Self::PostSessionWindDown => {
                "Post-session wind-down (16:00–17:00 Sydney time / AEST). Exiting open positions; goes completely idle at 17:00 Sydney time."
            }
        }
    }

    pub fn is_active_trading(&self) -> bool {
        matches!(self, Self::OpenSessionActive)
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, Self::IdleOffSession)
    }
}

fn default_grid_lookback() -> usize {
    45
}
fn default_grid_intervals() -> usize {
    4
}
fn default_open_delay() -> usize {
    0
}
fn default_stop_loss() -> f64 {
    0.1324
}
fn default_take_profit() -> f64 {
    0.0274
}
fn default_active_symbol() -> String {
    "AU.CSL".to_string()
}
fn default_mode() -> String {
    "SIMULATE".to_string()
}
fn default_allocation() -> f64 {
    0.95
}
fn default_workers() -> usize {
    2
}
fn default_max_cpu() -> f64 {
    78.0
}
fn default_interval() -> usize {
    60
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyParams {
    #[serde(default = "default_grid_lookback")]
    pub grid_lookback: usize,
    #[serde(default = "default_grid_intervals")]
    pub grid_intervals: usize,
    #[serde(default)]
    pub entry_mode: EntryMode,
    #[serde(default)]
    pub exit_mode: ExitMode,
    #[serde(default = "default_open_delay")]
    pub open_delay_minutes: usize,
    #[serde(default = "default_stop_loss")]
    pub stop_loss_pct: f64,
    #[serde(default = "default_take_profit")]
    pub take_profit_pct: f64,
    #[serde(default)]
    pub trailing_activation_pct: f64,
    #[serde(default)]
    pub trailing_stop_pct: f64,
}

impl Default for StrategyParams {
    fn default() -> Self {
        Self {
            grid_lookback: default_grid_lookback(),
            grid_intervals: default_grid_intervals(),
            entry_mode: EntryMode::AnyGridCross,
            exit_mode: ExitMode::AnyGridCrossDown,
            open_delay_minutes: default_open_delay(),
            stop_loss_pct: default_stop_loss(),
            take_profit_pct: default_take_profit(),
            trailing_activation_pct: 0.0,
            trailing_stop_pct: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradingSystemConfig {
    #[serde(default = "default_active_symbol")]
    pub active_symbol: String,
    #[serde(default)]
    pub active_symbols: Vec<String>,
    #[serde(default)]
    pub market: String,
    #[serde(default)]
    pub minute_intervals: Vec<usize>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default = "default_allocation")]
    pub portfolio_allocation: f64,
    #[serde(default = "default_workers")]
    pub research_workers: usize,
    #[serde(default = "default_max_cpu")]
    pub max_cpu_percent: f64,
}

impl Default for TradingSystemConfig {
    fn default() -> Self {
        Self {
            active_symbol: "AU.CSL".to_string(),
            active_symbols: vec!["AU.CSL".into(), "AU.MQG".into(), "AU.WBC".into()],
            market: "AU".to_string(),
            minute_intervals: vec![1, 2, 3, 4, 5, 6, 7, 8, 9],
            mode: "SIMULATE".to_string(),
            portfolio_allocation: 0.95,
            research_workers: 2,
            max_cpu_percent: 78.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolPaperConfig {
    pub symbol: String,
    #[serde(default = "default_interval")]
    pub interval: usize,
    #[serde(default = "default_mode")]
    pub mode: String,
    pub params: StrategyParams,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub updated_at: String,
}

/// Active paper position for a single symbol.
/// Hard rule: At most one position can exist per symbol at any time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaperPosition {
    pub symbol: String,
    pub qty: f64,
    pub entry_price: f64,
    pub peak_price: f64,
    pub trailing_armed: bool,
    pub entry_time: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridLevels {
    pub bottom: f64,
    pub lower_mid: f64,
    pub upper_mid: f64,
    pub top: f64,
    pub levels: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrategySignal {
    pub bar_time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub grid: GridLevels,
    pub buy_signal: bool,
    pub close_signal: bool,
    pub long_signal: bool,
    pub exit_signal: bool,
    pub entry_allowed: bool,
    pub session_exit: bool,
    pub entry_mode: String,
    pub exit_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trade {
    pub entry_time: String,
    pub exit_time: String,
    pub entry_price: f64,
    pub exit_price: f64,
    pub qty: f64,
    pub gross_pnl: f64,
    pub costs: f64,
    pub net_pnl: f64,
    pub return_pct: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BacktestResult {
    pub symbol: String,
    pub interval: usize,
    pub params: StrategyParams,
    pub trades: Vec<Trade>,
    pub total_return_pct: f64,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub max_drawdown: f64,
    pub total_trades: usize,
    pub sharpe: f64,
    pub ending_equity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromotionGate {
    pub allowed: bool,
    pub reason: String,
    pub beats_baseline: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyMarker {
    pub ts: i64,
    pub price: f64,
    pub is_buy: bool,
    pub label: String,
    pub pnl_pct: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SignalAlertType {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalAlert {
    pub id: String,
    pub timestamp: i64,
    pub time_str: String,
    pub symbol: String,
    pub alert_type: SignalAlertType,
    pub entry_price: f64,
    pub exit_price: Option<f64>,
    pub qty: f64,
    pub pnl_aud: Option<f64>,
    pub return_pct: Option<f64>,
    pub reason: String,
}

/// AustralianSuper MemberDirect superannuation portfolio constants:
/// Starting balance in MemberDirect is $200,000 AUD divided according to AustralianSuper MemberDirect rules:
/// - MemberDirect Cash Account (80% ceiling): $200,000 AUD
/// - Total Super Balance ($200k / 0.80): $250,000 AUD
/// - Core Super Pooled Option (20% mandatory floor): $50,000 AUD
/// - Minimum MemberDirect Cash Buffer: $400 AUD ($199,600 AUD active)
/// - Per Individual Stock / LIC Sizing Cap: 20% of total super balance = $50,000 AUD
pub const DEFAULT_MEMBER_DIRECT_BALANCE: f64 = tr_core::STARTING_MEMBER_DIRECT_AUD;
pub const DEFAULT_SUPER_BALANCE: f64 = tr_core::STARTING_SUPER_BALANCE_AUD;
pub const DEFAULT_CORE_SUPER_BALANCE: f64 = tr_core::STARTING_CORE_SUPER_AUD;
pub const DEFAULT_TESTING_BALANCE: f64 = tr_core::STARTING_PER_STOCK_ALLOCATION_AUD;

/// Returns promoted backtest statistics for a symbol:
/// (interval, return_pct, win_rate, profit_factor, total_trades, cumulative_pnl)
pub fn symbol_promoted_stats(ticker: &str) -> (usize, f64, f64, f64, usize, f64) {
    let clean = ticker.trim().trim_start_matches("AU.").trim_start_matches("US.").trim_end_matches(".AX");
    match clean {
        "CSL" => (360, 61.08, 100.0, 99.90, 10, 30_542.43),
        "MQG" => (360, 26.03, 100.0, 99.90, 8, 13_014.09),
        "WBC" => (360, 15.80, 85.7, 5.28, 7, 7_901.55),
        _ => (360, 0.0, 0.0, 0.0, 0, 0.0),
    }
}
