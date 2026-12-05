use crate::model::{
    EntryMode, ExitMode, GridLevels, MarketSessionPhase, StrategyParams, StrategySignal, TradeDirection,
};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, Utc};
use tr_core::Bar;

/// Calculates rolling causal price grid levels from prior completed high and low bars.
pub fn calculate_grid_levels(lookback: usize, intervals: usize, highs: &[f64], lows: &[f64]) -> Option<GridLevels> {
    let lookback = lookback.max(2);
    if highs.len() < lookback || lows.len() < lookback {
        return None;
    }

    let start = highs.len() - lookback;
    let mut prior_high = f64::NEG_INFINITY;
    let mut prior_low = f64::INFINITY;

    for &h in &highs[start..] {
        if h > prior_high {
            prior_high = h;
        }
    }
    for &l in &lows[start..] {
        if l < prior_low {
            prior_low = l;
        }
    }

    if !prior_high.is_finite() || !prior_low.is_finite() || prior_high <= prior_low {
        return None;
    }

    let span = prior_high - prior_low;
    let intervals = intervals.clamp(2, 20);

    let fractions: Vec<f64> = if intervals == 4 {
        vec![0.0, 0.25, 0.50, 1.0]
    } else if intervals < 4 {
        (0..intervals).map(|i| i as f64 / (intervals - 1) as f64).collect()
    } else {
        let mut set = vec![0.0, 0.25, 0.50, 1.0];
        for i in 1..intervals {
            let f = (i as f64 / intervals as f64 * 1_000_000.0).round() / 1_000_000.0;
            if !set.iter().any(|&x| (x - f).abs() < 1e-5) {
                set.push(f);
            }
        }
        set.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        set
    };

    let levels: Vec<f64> = fractions.iter().map(|&f| prior_low + span * f).collect();
    let bottom = levels[0];
    let top = *levels.last().unwrap_or(&prior_high);
    let lower_mid = prior_low + span * 0.25;
    let upper_mid = prior_low + span * 0.50;

    Some(GridLevels { bottom, lower_mid, upper_mid, top, levels })
}

/// Evaluates a live quote against the grid built from completed bars.
/// Returns `(entry_crossed, exit_crossed)` without waiting for a candle boundary.
pub fn evaluate_quote_crosses(
    previous_close: f64,
    current_price: f64,
    grid: &GridLevels,
    params: &StrategyParams,
) -> (bool, bool) {
    let entry = match params.entry_mode {
        EntryMode::AnyGridCross => grid.levels.iter().any(|level| previous_close <= *level && current_price > *level),
        EntryMode::TopBreakout => previous_close <= grid.top && current_price > grid.top,
        EntryMode::UpperHalfCross => previous_close <= grid.upper_mid && current_price > grid.upper_mid,
        EntryMode::LowerHalfCross => {
            (previous_close <= grid.lower_mid && current_price > grid.lower_mid)
                || (previous_close <= grid.bottom && current_price > grid.bottom)
        }
    };
    let exit = match params.exit_mode {
        ExitMode::AnyGridCrossDown => {
            grid.levels.iter().any(|level| previous_close >= *level && current_price < *level)
        }
        ExitMode::TopBreakdown => previous_close >= grid.top && current_price < grid.top,
        ExitMode::BottomBreakdown => previous_close >= grid.bottom && current_price < grid.bottom,
        ExitMode::LowerHalfBreakdown => {
            (previous_close >= grid.lower_mid && current_price < grid.lower_mid)
                || (previous_close >= grid.bottom && current_price < grid.bottom)
        }
    };
    (entry, exit)
}

/// Translates any UTC timestamp to US Eastern Time (ET), accurately switching between
/// Eastern Daylight Time (EDT: UTC-4) and Eastern Standard Time (EST: UTC-5).
pub fn utc_to_us_eastern(ts: i64) -> Option<DateTime<FixedOffset>> {
    let utc_dt = DateTime::from_timestamp(ts, 0)?;
    let year = utc_dt.year();

    // In the US, DST begins second Sunday in March at 02:00 local (07:00 UTC)
    // and ends first Sunday in November at 02:00 local (06:00 UTC).
    let march_first = NaiveDate::from_ymd_opt(year, 3, 1)?.and_hms_opt(0, 0, 0)?;
    let march_first_weekday = march_first.weekday().num_days_from_sunday();
    let second_sunday_day = if march_first_weekday == 0 { 8 } else { 1 + (7 - march_first_weekday) + 7 };
    let dst_start_naive = NaiveDate::from_ymd_opt(year, 3, second_sunday_day)?.and_hms_opt(7, 0, 0)?;
    let dst_start = DateTime::<Utc>::from_naive_utc_and_offset(dst_start_naive, Utc).timestamp();

    let nov_first = NaiveDate::from_ymd_opt(year, 11, 1)?.and_hms_opt(0, 0, 0)?;
    let nov_first_weekday = nov_first.weekday().num_days_from_sunday();
    let first_sunday_day = if nov_first_weekday == 0 { 1 } else { 1 + (7 - nov_first_weekday) };
    let dst_end_naive = NaiveDate::from_ymd_opt(year, 11, first_sunday_day)?.and_hms_opt(6, 0, 0)?;
    let dst_end = DateTime::<Utc>::from_naive_utc_and_offset(dst_end_naive, Utc).timestamp();

    let offset_seconds = if ts >= dst_start && ts < dst_end {
        -4 * 3600 // EDT (UTC-4)
    } else {
        -5 * 3600 // EST (UTC-5)
    };

    let offset = FixedOffset::east_opt(offset_seconds)?;
    Some(utc_dt.with_timezone(&offset))
}

/// Returns the current market session phase.
/// Bybit BTCUSDT perpetuals operate 24x7, so the session is always `OpenSessionActive`.
pub fn get_market_session_phase(_ts: i64) -> MarketSessionPhase {
    MarketSessionPhase::OpenSessionActive
}

/// Evaluates grid signals over a sequence of candlestick bars.
pub fn evaluate_signals(candles: &[Bar], params: &StrategyParams) -> Vec<StrategySignal> {
    let mut signals = Vec::with_capacity(candles.len());
    let lookback = params.grid_lookback.max(2);

    if candles.len() <= lookback {
        return signals;
    }

    let mut highs: Vec<f64> = Vec::with_capacity(candles.len());
    let mut lows: Vec<f64> = Vec::with_capacity(candles.len());

    for bar in candles {
        highs.push(bar.high);
        lows.push(bar.low);
    }

    for i in (lookback + 1)..candles.len() {
        let prev_highs = &highs[..i - 1];
        let prev_lows = &lows[..i - 1];

        let grid = match calculate_grid_levels(lookback, params.grid_intervals, prev_highs, prev_lows) {
            Some(g) => g,
            None => continue,
        };

        let cur_bar = &candles[i];
        let prev_bar = &candles[i - 1];

        let cur_open = cur_bar.open;
        let prev_open = prev_bar.open;
        let cur_close = cur_bar.close;

        // Check crossings across grid levels
        let mut open_cross_up = false;
        let mut open_cross_down = false;

        for &level in &grid.levels {
            if cur_open > level && prev_open <= level {
                open_cross_up = true;
            }
            if cur_open < level && prev_open >= level {
                open_cross_down = true;
            }
        }

        let top_breakout = cur_open > grid.top && prev_open <= grid.top;
        let bottom_breakout = cur_open > grid.bottom && prev_open <= grid.bottom;
        let top_breakdown = cur_open < grid.top && prev_open >= grid.top;
        let bottom_breakdown = cur_open < grid.bottom && prev_open >= grid.bottom;

        let upper_half_cross = top_breakout || (cur_open > grid.upper_mid && prev_open <= grid.upper_mid);
        let lower_half_cross = (cur_open > grid.lower_mid && prev_open <= grid.lower_mid)
            || (cur_open > grid.bottom && prev_open <= grid.bottom);
        let lower_half_breakdown = (cur_open < grid.lower_mid && prev_open >= grid.lower_mid) || bottom_breakdown;
        let upper_half_breakup = top_breakout || (cur_open > grid.upper_mid && prev_open <= grid.upper_mid);

        let buy_trigger = match params.entry_mode {
            EntryMode::AnyGridCross => open_cross_up,
            EntryMode::TopBreakout => top_breakout,
            EntryMode::UpperHalfCross => upper_half_cross,
            EntryMode::LowerHalfCross => lower_half_cross,
        };

        let close_trigger = match params.exit_mode {
            ExitMode::AnyGridCrossDown => open_cross_down,
            ExitMode::TopBreakdown => top_breakdown,
            ExitMode::BottomBreakdown => bottom_breakdown,
            ExitMode::LowerHalfBreakdown => lower_half_breakdown,
        };

        // Long only: require strictly bullish candle, non-zero volume, and active participation
        // (>= params.min_rel_volume of recent average volume, floored at 15%) so out-of-hours
        // low-volume or zero-volume candles do not trigger entries.
        let vol_start = i.saturating_sub(lookback);
        let vol_slice = &candles[vol_start..i];
        let avg_vol = if vol_slice.is_empty() {
            0.0
        } else {
            vol_slice.iter().map(|b| b.volume.max(0.0)).sum::<f64>() / vol_slice.len() as f64
        };
        let min_vol_ratio =
            if params.min_rel_volume.is_finite() { params.min_rel_volume.clamp(0.15, 3.0) } else { 0.25 };
        let has_volume = cur_bar.volume > 0.0 && (avg_vol <= 0.0 || cur_bar.volume >= min_vol_ratio * avg_vol);
        let bullish = cur_close > cur_open && cur_bar.high > cur_bar.low;
        let buy_signal = buy_trigger && bullish && has_volume;
        // Short entries mirror the configured entry mode downward. They must
        // not reuse `exit_mode`, otherwise changing the short exit rule also
        // changes where the position enters.
        let short_entry_trigger = match params.entry_mode {
            EntryMode::AnyGridCross => open_cross_down,
            EntryMode::TopBreakout => top_breakdown,
            EntryMode::UpperHalfCross => top_breakdown || (cur_open < grid.upper_mid && prev_open >= grid.upper_mid),
            EntryMode::LowerHalfCross => lower_half_breakdown,
        };
        let short_entry = short_entry_trigger && cur_close < cur_open && has_volume;
        // Exit modes are directional mirrors: a short exits on the upward
        // counterpart of the configured long-side downward breakdown.
        let short_exit_trigger = match params.exit_mode {
            ExitMode::AnyGridCrossDown => open_cross_up,
            ExitMode::TopBreakdown => top_breakout,
            ExitMode::BottomBreakdown => bottom_breakout,
            ExitMode::LowerHalfBreakdown => upper_half_breakup,
        };
        let close_signal =
            if matches!(params.direction, TradeDirection::Short) { short_exit_trigger } else { close_trigger };
        let entry_signal = match params.direction {
            TradeDirection::Long => buy_signal,
            TradeDirection::Short => short_entry,
        };

        signals.push(StrategySignal {
            bar_time: cur_bar.ts,
            open: cur_bar.open,
            high: cur_bar.high,
            low: cur_bar.low,
            close: cur_bar.close,
            grid,
            buy_signal: entry_signal,
            close_signal,
            long_signal: entry_signal,
            reverse_signal: if matches!(params.direction, TradeDirection::Short) { buy_signal } else { short_entry },
            exit_signal: close_signal,
            entry_mode: format!("{:?}", params.entry_mode),
            exit_mode: format!("{:?}", params.exit_mode),
        });
    }

    signals
}

/// Evaluates the strategy signal for the latest completed candle.
pub fn strategy_signal_latest(candles: &[Bar], params: &StrategyParams) -> anyhow::Result<StrategySignal> {
    let signals = evaluate_signals(candles, params);
    signals.into_iter().last().ok_or_else(|| anyhow::anyhow!("insufficient candles for grid strategy"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ExitMode;

    #[test]
    fn zero_and_low_volume_or_flat_candles_do_not_trigger_buys() {
        let params = StrategyParams {
            grid_lookback: 5,
            grid_intervals: 4,
            entry_mode: EntryMode::AnyGridCross,
            exit_mode: ExitMode::AnyGridCrossDown,
            ..StrategyParams::default()
        };
        let mut bars: Vec<Bar> = (0..10)
            .map(|i| {
                let base = 100.0 + (i % 3) as f64;
                Bar { ts: i * 60, open: base, high: base + 1.5, low: base - 0.5, close: base + 0.5, volume: 1000.0 }
            })
            .collect();
        // Zero-volume crossover bar must be rejected
        bars.push(Bar { ts: 600, open: 102.0, high: 103.0, low: 101.5, close: 102.5, volume: 0.0 });
        // Low-volume (<15% of avg 1000) crossover bar must be rejected
        bars.push(Bar { ts: 660, open: 102.0, high: 103.0, low: 101.5, close: 102.5, volume: 50.0 });
        // Flat doji crossover bar must be rejected even with volume
        bars.push(Bar { ts: 720, open: 102.0, high: 102.5, low: 101.5, close: 102.0, volume: 1000.0 });

        let signals = evaluate_signals(&bars, &params);
        let tail = &signals[signals.len() - 3..];
        assert!(tail.iter().all(|s| !s.long_signal), "Expected zero-vol, low-vol, and flat bars to not buy");
    }
}
