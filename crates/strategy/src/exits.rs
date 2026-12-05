use crate::model::StrategyParams;

/// Evaluates intrabar risk exits and AI-assisted dynamic trailing stops.
#[derive(Debug, Clone)]
pub struct RiskTracker {
    pub symbol: String,
    pub entry_price: f64,
    pub qty: f64,
    pub peak_price: f64,
    pub params: StrategyParams,
}

impl RiskTracker {
    /// Approximate round-trip taker fees plus a small execution buffer. This is
    /// deliberately expressed as an underlying-price move, not a leveraged
    /// return, so a protected trade cannot give back its fee budget.
    const PROFIT_LOCK_BUFFER_PCT: f64 = 0.0015;

    pub fn new(symbol: String, entry_price: f64, qty: f64, params: StrategyParams) -> Self {
        Self { symbol, entry_price, qty, peak_price: entry_price, params }
    }

    /// Evaluates executable intrabar risk exits without consuming a signal bar.
    pub fn evaluate_intrabar_exit(&mut self, current_price: f64) -> Option<&'static str> {
        if self.qty <= 0.0 || self.entry_price <= 0.0 || current_price <= 0.0 {
            return None;
        }

        let short = matches!(self.params.direction, crate::model::TradeDirection::Short);
        if short {
            self.peak_price = self.peak_price.min(current_price);
        } else if current_price > self.peak_price {
            self.peak_price = current_price;
        }

        // The hard stop always remains active.
        if self.params.stop_loss_pct > 0.0
            && ((short && current_price >= self.entry_price * (1.0 + self.params.stop_loss_pct))
                || (!short && current_price <= self.entry_price * (1.0 - self.params.stop_loss_pct)))
        {
            return Some("STOP_LOSS");
        }

        // A configured take-profit remains an executable win even after the
        // adaptive trail has armed. The trail protects a reversal; it must not
        // suppress a target that has already been reached.
        if self.params.take_profit_pct > 0.0
            && if short {
                current_price <= self.entry_price * (1.0 - self.params.take_profit_pct)
            } else {
                current_price >= self.entry_price * (1.0 + self.params.take_profit_pct)
            }
        {
            return Some("TAKE_PROFIT");
        }

        // Protect a small realized edge before waiting for the much larger
        // configured trailing activation. At 9x isolated leverage, a modest
        // underlying move is already material P&L; waiting for the raw
        // multi-percent activation can turn a winning trade into a loss.
        if self.profit_lock_armed()
            && ((short && current_price >= self.profit_lock_price())
                || (!short && current_price <= self.profit_lock_price()))
        {
            return Some("PROFIT_LOCK");
        }

        // Once activated, the ratchet replaces fixed take-profit and exits only
        // after a pullback from the highest observed price.
        let trailing_armed = self.is_trailing_armed();
        let trailing_stop = self.adaptive_trailing_stop_pct();

        if trailing_armed
            && ((short && current_price >= self.peak_price * (1.0 + trailing_stop))
                || (!short && current_price <= self.peak_price * (1.0 - trailing_stop)))
        {
            return Some("TRAILING_STOP");
        }

        None
    }

    /// Returns whether the trailing stop is currently armed.
    pub fn is_trailing_armed(&self) -> bool {
        let activation = self.adaptive_trailing_activation_pct();
        activation > 0.0
            && self.params.trailing_stop_pct > 0.0
            && if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                self.peak_price <= self.entry_price * (1.0 - activation)
            } else {
                self.peak_price >= self.entry_price * (1.0 + activation)
            }
    }

    /// Returns the current stop level if trailing is armed.
    pub fn trailing_stop_price(&self) -> Option<f64> {
        if self.is_trailing_armed() {
            let trail = self.adaptive_trailing_stop_pct();
            Some(if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                self.peak_price * (1.0 + trail)
            } else {
                self.peak_price * (1.0 - trail)
            })
        } else if self.profit_lock_armed() {
            Some(self.profit_lock_price())
        } else {
            None
        }
    }

    /// Starts protecting profit at the smaller of the configured activation
    /// and a volatility-safe early threshold derived from take-profit. This
    /// keeps old persisted strategies safe while allowing the optimizer to
    /// tighten the threshold further when evidence supports it.
    pub fn adaptive_trailing_activation_pct(&self) -> f64 {
        self.params.trailing_activation_pct.min(self.params.take_profit_pct.max(0.016) * 0.25).max(0.004)
    }

    /// A tighter trail is used after the adaptive activation point. The raw
    /// configured trail remains an upper bound, never a reason to leave a
    /// profitable BTC move unprotected.
    pub fn adaptive_trailing_stop_pct(&self) -> f64 {
        self.params.trailing_stop_pct.min(self.adaptive_trailing_activation_pct() * 0.5).max(0.002)
    }

    pub fn profit_lock_armed(&self) -> bool {
        let activation = 0.004_f64.min(self.adaptive_trailing_activation_pct());
        if matches!(self.params.direction, crate::model::TradeDirection::Short) {
            self.peak_price <= self.entry_price * (1.0 - activation)
        } else {
            self.peak_price >= self.entry_price * (1.0 + activation)
        }
    }

    pub fn profit_lock_price(&self) -> f64 {
        let short = matches!(self.params.direction, crate::model::TradeDirection::Short);
        if short {
            self.entry_price * (1.0 - Self::PROFIT_LOCK_BUFFER_PCT)
        } else {
            self.entry_price * (1.0 + Self::PROFIT_LOCK_BUFFER_PCT)
        }
    }

    /// Returns the executable underlying price for an intrabar risk trigger.
    /// The candle may continue past the trigger before it closes; using the
    /// close would introduce a directionally wrong fill, especially for
    /// shorts that touched profit and then rebounded.
    pub fn executable_exit_price(&self, reason: &str, trigger_price: f64) -> f64 {
        match reason {
            "STOP_LOSS" => {
                if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                    self.entry_price * (1.0 + self.params.stop_loss_pct)
                } else {
                    self.entry_price * (1.0 - self.params.stop_loss_pct)
                }
            }
            "TAKE_PROFIT" => {
                if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                    self.entry_price * (1.0 - self.params.take_profit_pct)
                } else {
                    self.entry_price * (1.0 + self.params.take_profit_pct)
                }
            }
            "PROFIT_LOCK" => self.profit_lock_price(),
            "TRAILING_STOP" => self.trailing_stop_price().unwrap_or(trigger_price),
            _ => trigger_price,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RiskTracker;
    use crate::model::{StrategyParams, TradeDirection};

    fn short_params() -> StrategyParams {
        StrategyParams {
            direction: TradeDirection::Short,
            stop_loss_pct: 0.10,
            take_profit_pct: 0.05,
            trailing_activation_pct: 0.03,
            trailing_stop_pct: 0.02,
            ..StrategyParams::default()
        }
    }

    #[test]
    fn short_take_profit_and_stop_are_inverted() {
        let mut tp_params = short_params();
        tp_params.trailing_activation_pct = 0.0;
        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, tp_params);
        assert_eq!(tracker.evaluate_intrabar_exit(94.0), Some("TAKE_PROFIT"));

        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, short_params());
        assert_eq!(tracker.evaluate_intrabar_exit(111.0), Some("STOP_LOSS"));
    }

    #[test]
    fn short_trailing_ratchets_down_and_exits_on_rebound() {
        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, short_params());
        assert_eq!(tracker.evaluate_intrabar_exit(96.0), None);
        assert!(tracker.is_trailing_armed());
        assert_eq!(tracker.peak_price, 96.0);
        assert!((tracker.trailing_stop_price().unwrap() - 96.6).abs() < 1e-9);
        assert_eq!(tracker.evaluate_intrabar_exit(98.0), Some("TRAILING_STOP"));
    }

    #[test]
    fn early_profit_lock_protects_short_before_large_trailing_activation() {
        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, short_params());
        assert!(!tracker.is_trailing_armed());
        assert_eq!(tracker.evaluate_intrabar_exit(99.5), None);
        assert!(tracker.profit_lock_armed());
        assert!((tracker.profit_lock_price() - 99.85).abs() < 1e-9);
        assert_eq!(tracker.evaluate_intrabar_exit(99.86), Some("PROFIT_LOCK"));
    }

    #[test]
    fn early_profit_lock_protects_long_before_large_trailing_activation() {
        let mut params = short_params();
        params.direction = crate::model::TradeDirection::Long;
        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, params);
        assert_eq!(tracker.evaluate_intrabar_exit(100.5), None);
        assert!(tracker.profit_lock_armed());
        assert!((tracker.profit_lock_price() - 100.15).abs() < 1e-9);
        assert_eq!(tracker.evaluate_intrabar_exit(100.15), Some("PROFIT_LOCK"));
    }

    #[test]
    fn intrabar_exit_fill_uses_trigger_not_later_candle_close() {
        let mut tracker = RiskTracker::new("BTCUSDT".into(), 100.0, 1.0, short_params());
        assert_eq!(tracker.evaluate_intrabar_exit(94.0), Some("TAKE_PROFIT"));
        assert_eq!(tracker.executable_exit_price("TAKE_PROFIT", 94.0), 95.0);
    }
}
