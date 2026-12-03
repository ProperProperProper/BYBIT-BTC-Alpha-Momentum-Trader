//! Autonomous Headless US-QFEX Paper Trading Bot
//!
//! Executes hands-free 24x7 unattended zero-leverage paper trading on US equities
//! via QFEX using 1m–9m candle signals, trailing stops, and risk management.

use anyhow::Result;
use std::path::PathBuf;
use std::time::Duration;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use tr_strategy::{PaperTradingBot, get_market_session_phase, utc_to_us_eastern};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    println!("\x1b[1;36m================================================================================\x1b[0m");
    println!("\x1b[1;33m      🇺🇸 US-QFEX ALPHA MOMENTUM TRADER · AUTONOMOUS PAPER TRADING BOT 🇺🇸\x1b[0m");
    println!("\x1b[1;32m                 Hands-Free 24x7 Zero-Leverage Execution Daemon\x1b[0m");
    println!("\x1b[1;36m================================================================================\x1b[0m");
    println!(" • Timeframes:         \x1b[1;32m1m–9m US Equity / QFEX Perpetual Candles\x1b[0m");
    println!(
        " • Capital Structure:  \x1b[1;33m$100.00 USD\x1b[0m Starting Balance | \x1b[1;37mStrict 1.0x Zero Leverage\x1b[0m"
    );
    println!(" • Fee Schedule:       QFEX Single-Stock (0.10% taker / 0.05% maker)");
    println!(" • Invariant:          Strictly \x1b[1;32mmax 1 position per symbol\x1b[0m | Max 4 concurrent positions");
    println!(" • Qualification Gate: \x1b[1;32m>=80% Win Rate Alpha Strategy\x1b[0m");
    println!("\x1b[1;36m================================================================================\x1b[0m\n");

    let root = PathBuf::from(".");
    let mut bot = PaperTradingBot::new(root);
    let _ = bot.reload_config();
    bot.running = true;

    let now_ts = chrono::Utc::now().timestamp();
    let phase = get_market_session_phase(now_ts);
    let et_str = utc_to_us_eastern(now_ts)
        .map(|et| et.format("%Y-%m-%d %H:%M:%S ET").to_string())
        .unwrap_or_else(|| "ET".into());

    println!("\x1b[1;34m[INIT]\x1b[0m Starting unattended 24x7 paper trading at {}", et_str);
    println!("\x1b[1;34m[INIT]\x1b[0m Current Market Session: \x1b[1;35m{:?}\x1b[0m ({})", phase, phase.description());
    println!(
        "\x1b[1;34m[INIT]\x1b[0m Active Symbol: \x1b[1;33m{}\x1b[0m | Interval: \x1b[1;32m{}m\x1b[0m",
        bot.active_symbol, bot.active_interval
    );
    println!(
        "\x1b[1;34m[INIT]\x1b[0m Cash Balance: \x1b[1;32m${:.2} USD\x1b[0m | Open Positions: {}",
        bot.paper_balance,
        bot.positions.len()
    );
    println!("\x1b[1;32m[READY]\x1b[0m Bot loop running. Press Ctrl+C to terminate cleanly.\n");

    let mut tick_count: u64 = 0;
    let mut tick_timer = tokio::time::interval(Duration::from_secs(3));

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("\n\x1b[1;33m[SHUTDOWN]\x1b[0m Received Ctrl+C. Saving paper trading state...");
                println!("\x1b[1;32m[SHUTDOWN]\x1b[0m Final Cash Balance: ${:.2} USD | Recorded Trades: {}", bot.paper_balance, bot.trade_history.len());
                println!("\x1b[1;32m[SHUTDOWN]\x1b[0m Paper bot stopped cleanly.");
                break;
            }
            _ = tick_timer.tick() => {
                tick_count += 1;
                let now_ts = chrono::Utc::now().timestamp();
                let current_phase = get_market_session_phase(now_ts);
                let et_clock = utc_to_us_eastern(now_ts)
                    .map(|s| s.format("%H:%M:%S").to_string())
                    .unwrap_or_default();

                match bot.tick().await {
                    Ok(Some(event)) => {
                        println!("\x1b[1;32m[EXECUTION · {} ET]\x1b[0m {}", et_clock, event);
                    }
                    Ok(None) => {
                        if tick_count % 20 == 1 {
                            let pos_summary = if bot.positions.is_empty() {
                                "Flat (0 positions)".to_string()
                            } else {
                                let parts: Vec<String> = bot.positions.values()
                                    .map(|p| format!("{}: {:.3} @ ${:.2}", p.symbol, p.qty, p.entry_price))
                                    .collect();
                                parts.join(", ")
                            };
                            println!(
                                "\x1b[1;30m[{} ET]\x1b[0m Tick #{} | Phase: {:<18} | Cash: ${:.2} USD | Positions: [{}]",
                                et_clock, tick_count, format!("{:?}", current_phase), bot.paper_balance, pos_summary
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("\x1b[1;31m[TICK ERROR · {} ET]\x1b[0m {}", et_clock, e);
                    }
                }
            }
        }
    }

    Ok(())
}
