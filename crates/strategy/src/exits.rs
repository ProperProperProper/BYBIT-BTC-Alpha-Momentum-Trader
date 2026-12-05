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

        // Once activated, the ratchet replaces fixed take-profit and exits only
        // after a pullback from the highest observed price.
        let trailing_armed = self.params.trailing_activation_pct > 0.0
            && self.params.trailing_stop_pct > 0.0
            && if short {
                self.peak_price <= self.entry_price * (1.0 - self.params.trailing_activation_pct)
            } else {
                self.peak_price >= self.entry_price * (1.0 + self.params.trailing_activation_pct)
            };

        if trailing_armed
            && ((short && current_price >= self.peak_price * (1.0 + self.params.trailing_stop_pct))
                || (!short && current_price <= self.peak_price * (1.0 - self.params.trailing_stop_pct)))
        {
            return Some("TRAILING_STOP");
        }

        if !trailing_armed
            && self.params.take_profit_pct > 0.0
            && if short {
                current_price <= self.entry_price * (1.0 - self.params.take_profit_pct)
            } else {
                current_price >= self.entry_price * (1.0 + self.params.take_profit_pct)
            }
        {
            return Some("TAKE_PROFIT");
        }

        None
    }

    /// Returns whether the trailing stop is currently armed.
    pub fn is_trailing_armed(&self) -> bool {
        self.params.trailing_activation_pct > 0.0
            && self.params.trailing_stop_pct > 0.0
            && if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                self.peak_price <= self.entry_price * (1.0 - self.params.trailing_activation_pct)
            } else {
                self.peak_price >= self.entry_price * (1.0 + self.params.trailing_activation_pct)
            }
    }

    /// Returns the current stop level if trailing is armed.
    pub fn trailing_stop_price(&self) -> Option<f64> {
        if self.is_trailing_armed() {
            Some(if matches!(self.params.direction, crate::model::TradeDirection::Short) {
                self.peak_price * (1.0 + self.params.trailing_stop_pct)
            } else {
                self.peak_price * (1.0 - self.params.trailing_stop_pct)
            })
        } else {
            None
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
        assert!((tracker.trailing_stop_price().unwrap() - 97.92).abs() < 1e-9);
        assert_eq!(tracker.evaluate_intrabar_exit(98.0), Some("TRAILING_STOP"));
    }
}
