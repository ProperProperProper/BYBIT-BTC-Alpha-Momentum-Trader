# US-QFEX-Alpha-Momentum-Trader

A Rust desktop application for 24-hour US equities & QFEX market-data viewing, DRBT-Grid strategy research, backtesting, and 24/7 paper-trading workflows.

<img width="1460" alt="Application screenshot" src="https://github.com/user-attachments/assets/3ca5b816-5f70-40bc-826a-f3c919429c5b" />

## Requirements

macOS 14 or newer, Rust 1.85 or newer, and the system libraries required by the Rust dependencies. Apple Silicon is the primary target.

## Key Features

- **DRBT-Grid Strategy Engine**: Multi-timeframe (`360m` Custom Daily) Donchian quartile grid breakout, causal next-bar backtesting, and paper-trading execution.
- **Self-Supervised JEPA (`jepa.rs`)**: 8-D latent market-state predictor using log returns and 10-bar DCT-II frequency rhythm, with elastic identity regularization, VICReg-style variance floor, persistent `jepa_weights.json`, and causal entry gating.
- **Native AI Agents**: 4-stage DRBT-Grid analysis pipeline (`Technical Analyst` → `Bull & Bear Researchers` → `Risk Manager` → `Portfolio Manager`) running on NVIDIA NIM (via macOS Keychain `NVIDIA_API_KEY`) or a local OpenAI-compatible gateway, triggered manually or automatically on every Custom Daily candle close.
- **Stealth Recursive Observer**: Non-blocking background observer (E-core QoS) that distills multi-agent reasoning traces via a local model into `local_reasoning_adapter.jsonl` for continuous learning.
- **Reliable Alerts**: Queued in-app modals, immediate macOS banner + sound notifications, and Android push delivery.

## Quick start

```sh
git clone https://github.com/ProperProperProper/US-QFEX-Alpha-Momentum-Trader.git
cd US-QFEX-Alpha-Momentum-Trader
cargo run --release
```

For the sample provider, run `TR_PROVIDER=sample cargo run --release`.

## Architecture

The Rust workspace separates the desktop application (`app/`), server (`server/`), and reusable crates under `crates/`. See `docs/` for design notes and `scripts/` for build and maintenance tasks.

## Safety and limitations

Review `trading_system.json`, market-data provider settings, and execution mode before use. Use paper mode for evaluation. Backtests and simulated results do not predict future performance; this software is not financial advice.

## Checks

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo check --workspace
```
