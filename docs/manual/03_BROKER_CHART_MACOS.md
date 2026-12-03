# Chapter 3: `tr-broker`, `tr-chart`, and `tr-macos`

## 1. `tr-broker` (`crates/broker/src/`)
- **`model.rs`**: `Account`, `Position`, `Order`, `InstrumentKind` (`Stock`, `Etf`, `Option`, `Future`), `Portfolio`, `totals()`.
- **`client.rs` / `trading.rs`**: Signed broker-gateway order preview, placement, cancellation, and capability checks.
- **`secrets.rs`**: macOS Keychain & private file-store secret management (never logs secrets in `Debug`).
- **`sample.rs`**: Deterministic offline simulator for unit/integration tests.

## 2. `tr-chart` (`crates/chart/src/`)
- **`gpu.rs`**: `wgpu` instanced candlestick, volume, and line-series renderer (`SeriesGpu::build`, `ChartCallback`, `Reveal`).
- **`scene.rs`**: `ChartType` (`Candles`, `Bars`, `Line`, `Area`), `PricePane`, `Overlay`, `LineKind`, `marker_ref`.
- **`viewport.rs` & `scale.rs`**: `Viewport` (zoom, pan, `visible_range`) and `PriceScale` (linear/log).
- **`drawings.rs`**: Interactive chart drawing tools (`Anchor`, `Drawing`, `Shape`, `Tool`).

## 3. `tr-macos` (`crates/macos/src/`)
- **`send_desktop_notification(title, subtitle, body, sound)`**: Native macOS banner notifications.
- **`show_system_modal_alert(title, body, is_buy)`**: Native macOS alert modal for live BUY/SELL signals.
- **`play_loud_alarm_sequence(is_buy)`**: Audio alert sequence on signal execution.
