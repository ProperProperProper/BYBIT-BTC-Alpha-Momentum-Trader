//! Autonomous Headless ASX Paper Trading Bot
//!
//! Executes hands-free unattended paper trading under AustralianSuper MemberDirect
//! rules using Custom Daily (360m session) candle signals, trailing stops, and risk management.

use anyhow::Result;
use std::path::PathBuf;
use std::time::Duration;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use tr_data::AsxClient;
use tr_strategy::{PaperTradingBot, get_market_session_phase, utc_to_sydney_time};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    println!("\x1b[1;36m================================================================================\x1b[0m");
    println!("\x1b[1;33m       🇦🇺 ASX ALPHA MOMENTUM TRADER · AUTONOMOUS PAPER TRADING BOT 🇦🇺\x1b[0m");
    println!("\x1b[1;32m                 Hands-Free Unattended Execution Daemon\x1b[0m");
    println!("\x1b[1;36m================================================================================\x1b[0m");
    println!(" • Timeframe:          \x1b[1;32mCustom Daily (360-minute regular ASX session candle)\x1b[0m");
    println!(
        " • Capital Structure:  \x1b[1;33m$200,000 AUD\x1b[0m MemberDirect Cash | \x1b[1;37m$50,000 AUD\x1b[0m Core Super Floor"
    );
    println!(
        " • Allocation Caps:    \x1b[1;37m20% ($50k AUD)\x1b[0m ASX 300 / LICs | \x1b[1;37m80% ($200k AUD)\x1b[0m Approved ETFs"
    );
    println!(" • Min Cash Buffer:    \x1b[1;37m$400 AUD\x1b[0m (strictly reserved for account fees/settlement)");
    println!(" • Fee Schedule:       Tiered MemberDirect ($10 / $10+0.08% / $40+0.04%)");
    println!(" • Invariant:          Strictly \x1b[1;32mmax 1 position per symbol\x1b[0m | Max 4 concurrent positions");
    println!(" • Qualification Gate: \x1b[1;32m>=80% Win Rate Alpha Strategy\x1b[0m");
    println!("\x1b[1;36m================================================================================\x1b[0m\n");

    let root = PathBuf::from(".");
    let client = AsxClient::default();
    let mut bot = PaperTradingBot::new(client, root);
    let _ = bot.reload_config();
    bot.running = true;

    let now_ts = chrono::Utc::now().timestamp();
    let phase = get_market_session_phase(now_ts);
    let syd_str = utc_to_sydney_time(now_ts)
        .map(|syd| syd.format("%Y-%m-%d %H:%M:%S AEDT").to_string())
        .unwrap_or_else(|| "Sydney".into());

    println!("\x1b[1;34m[INIT]\x1b[0m Starting unattended autonomous paper trading at {}", syd_str);
    println!("\x1b[1;34m[INIT]\x1b[0m Current Market Session: \x1b[1;35m{:?}\x1b[0m ({})", phase, phase.description());
    println!(
        "\x1b[1;34m[INIT]\x1b[0m Active Symbol: \x1b[1;33m{}\x1b[0m | Interval: \x1b[1;32mCustom Daily (360m)\x1b[0m",
        bot.active_symbol
    );
    println!(
        "\x1b[1;34m[INIT]\x1b[0m Cash Balance: \x1b[1;32m${:.2} AUD\x1b[0m | Open Positions: {}",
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
                println!("\x1b[1;32m[SHUTDOWN]\x1b[0m Final Cash Balance: ${:.2} AUD | Recorded Trades: {}", bot.paper_balance, bot.trade_history.len());
                println!("\x1b[1;32m[SHUTDOWN]\x1b[0m Paper bot stopped cleanly.");
                break;
            }
            _ = tick_timer.tick() => {
                tick_count += 1;
                let now_ts = chrono::Utc::now().timestamp();
                let current_phase = get_market_session_phase(now_ts);
                let syd_clock = utc_to_sydney_time(now_ts)
                    .map(|s| s.format("%H:%M:%S").to_string())
                    .unwrap_or_default();

                match bot.tick().await {
                    Ok(Some(event)) => {
                        println!("\x1b[1;32m[EXECUTION · {} Sydney]\x1b[0m {}", syd_clock, event);
                    }
                    Ok(None) => {
                        if tick_count % 20 == 1 {
                            let pos_summary = if bot.positions.is_empty() {
                                "Flat (0 positions)".to_string()
                            } else {
                                let parts: Vec<String> = bot.positions.values()
                                    .map(|p| format!("{}: {:.0} @ ${:.2}", p.symbol, p.qty, p.entry_price))
                                    .collect();
                                parts.join(", ")
                            };
                            println!(
                                "\x1b[1;30m[{}]\x1b[0m Tick #{} | Phase: {:<18} | Cash: ${:.2} AUD | Positions: [{}]",
                                syd_clock, tick_count, format!("{:?}", current_phase), bot.paper_balance, pos_summary
                            );
                        }
                    }
                    Err(e) => {
                        eprintln!("\x1b[1;31m[TICK ERROR · {} Sydney]\x1b[0m {}", syd_clock, e);
                    }
                }
            }
        }
    }

    Ok(())
}
