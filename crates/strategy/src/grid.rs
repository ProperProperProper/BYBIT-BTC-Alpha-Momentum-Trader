use crate::model::{EntryMode, ExitMode, GridLevels, MarketSessionPhase, StrategyParams, StrategySignal};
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

pub use tr_core::utc_to_sydney_time;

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

/// Evaluates the market session lifecycle phase for ASX trading (Sydney time AEST/AEDT):
/// - IdleOffSession: 17:00 Sydney through 09:00 Sydney (and weekends) -> Completely idle, doing nothing.
/// - WakingPreSession: 09:00 to 10:00 Sydney (wakes 1 hour before ASX open) -> Warm-up, prep quotes/levels, no entries.
/// - OpenSessionActive: 10:00 to 16:00 Sydney -> Open ASX session trading (with open delay if configured).
/// Returns the current market session phase.
/// QFEX operates 24x7, so the session is always `OpenSessionActive`.
pub fn get_market_session_phase(_ts: i64) -> MarketSessionPhase {
    MarketSessionPhase::OpenSessionActive
}

/// Checks if entry is allowed. QFEX trades 24x7, so entries are always permitted.
pub fn is_entry_allowed(_ts: i64, _open_delay_minutes: usize) -> bool {
    true
}

/// Checks if session exit is due. QFEX trades 24x7 with no daily market close.
pub fn is_session_exit_due(_ts: i64) -> bool {
    false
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
        let top_breakdown = cur_open < grid.top && prev_open >= grid.top;
        let bottom_breakdown = cur_open < grid.bottom && prev_open >= grid.bottom;

        let upper_half_cross = top_breakout || (cur_open > grid.upper_mid && prev_open <= grid.upper_mid);
        let lower_half_cross = (cur_open > grid.lower_mid && prev_open <= grid.lower_mid)
            || (cur_open > grid.bottom && prev_open <= grid.bottom);
        let lower_half_breakdown = (cur_open < grid.lower_mid && prev_open >= grid.lower_mid) || bottom_breakdown;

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

        // Long only: bullish candle required (close >= open)
        let bullish = cur_close >= cur_open;
        let buy_signal = buy_trigger && bullish;
        let close_signal = close_trigger;

        // GRID_OPEN_CROSS (PGRID) delays do not need to exist anymore:
        let entry_allowed = is_entry_allowed(cur_bar.ts, params.open_delay_minutes);

        signals.push(StrategySignal {
            bar_time: cur_bar.ts,
            open: cur_bar.open,
            high: cur_bar.high,
            low: cur_bar.low,
            close: cur_bar.close,
            grid,
            buy_signal,
            close_signal,
            long_signal: buy_signal && entry_allowed,
            exit_signal: close_signal,
            entry_allowed,
            session_exit: false,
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
