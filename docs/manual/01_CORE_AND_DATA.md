# Chapter 1: `tr-core` & `tr-data` — Domain Primitives, QFEX Client, and Immutable Storage

## 1. `tr-core` (`crates/core/src/`)

### 1.1 `bar.rs` — OHLCV & Session Primitives
- **`pub struct Bar`**: `{ pub ts: i64, pub open: f64, pub high: f64, pub low: f64, pub close: f64, pub volume: f64 }`.
  - `ts` is Unix epoch seconds (UTC). All strategy and chart pipelines sort ascending by `ts` and deduplicate by `ts`.
- **`pub struct Series`**: `{ pub symbol: String, pub tf: Timeframe, pub bars: Vec<Bar> }`.
- **Session Helpers:** `utc_to_sydney_time(ts)`, `is_session_trading_day(date)`, `prev_session_trading_day(date)`, `is_session_holiday(date)`, `session_holiday_name(date)`, `is_session_early_close(date)`, `group_sessions_by_week(bars)`, `group_candles_by_date(bars)`, `aggregate_custom_daily(bars)`.

### 1.2 `timeframe.rs` — Canonical & Strategy Timeframes
- **`pub enum Timeframe`**: `M1, M2, M3, M4, M5, M6, M7, M8, M9, M14, M19, M29, M44, M59, H1, H6, CustomDaily`.
- **`Timeframe::ALL`**: `[M1, M4, M7, M9, M14, M19, M29, M44, M59, H1]` — canonical `1m` feed plus the 9 strategy aggregate intervals.
- **`Timeframe::resample(&self, bars_1m: &[Bar]) -> Vec<Bar>`**: Aggregates `1m` bars into bucketed OHLCV bars (`ts` aligned to interval boundary).

### 1.3 `security.rs` & `catalog.rs`
- **`pub enum AssetClass`**: `Equity, Etf, Crypto, Forex, Index, Commodity, Bond, Perp`.
- **`pub struct Security`**: `{ ticker, name, class, yellow_key, ... }` with `key()` normalization.
- **`looks_like_ticker(s: &str) -> bool`** & **`is_fiat(code: &str) -> bool`**.

---

## 2. `tr-data` (`crates/data/src/`)

### 2.1 `qfex.rs` — QFEX 24×7 US-Equity Perpetuals Client
- **Constants:**
  - `QFEX_INITIAL_CANDLE_LIMIT: usize = 1000` (per-request API cap).
  - `QFEX_STOCK_TAKER_FEE_RATE: f64 = 0.0010` (10 bps).
  - `QFEX_STOCK_MAKER_FEE_RATE: f64 = 0.0005` (5 bps).
- **Symbol Normalization:**
  - `pub fn to_qfex_symbol(symbol: &str) -> String`: Normalizes equity tickers to `<TICKER>-USD`.
  - `pub fn from_qfex_symbol(symbol: &str) -> String`: Strips `-USD`.
- **Authentication & Signing:**
  - `QfexCredentials::from_env() -> Option<Self>`: Reads `QFEX_PUBLIC_KEY` / `QFEX_SECRET_KEY` (with macOS Keychain fallback).
  - `QfexCredentials::sign(&self, nonce: &str, unix_ts: u64) -> Result<String>`: HMAC-SHA256 signature.
- **Rate Limiting & Retry:**
  - `pub fn parse_retry_after(header_val: Option<&str>, attempt: u32) -> Duration`: Parses `Retry-After` seconds or computes exponential backoff (`2^attempt`s).
  - `QfexClient::pace_request(&self)`: Enforces `>= 1,000ms` between HTTP requests.
  - `QfexClient::send_get_with_retry(&self, url: &str, query: &[(&str, &str)]) -> Result<reqwest::Response>`: Paced GET with automatic `429` / `503` retry.
- **Market Data & Execution:**
  - `fetch_single_stock_symbols(&self) -> Result<Vec<String>>`: Discovers active QFEX `-USD` single-stock contracts, permanently excluding `ANT-USD` and `OMH-USD`.
  - `fetch_1m_candles_range(&self, symbol: &str, from_ts: i64, to_ts: i64) -> Result<Vec<Bar>>`: Fetches `1MIN` bars in `[from_ts, to_ts]` via `fromISO`/`toISO`, sorted & deduplicated by `ts`.
  - `fetch_candles(&self, symbol: &str, interval: &str, limit: usize) -> Result<Vec<Bar>>`: Fetches up to `1,000` bars and resamples `M2..M9`.
  - `fetch_hourly_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>>`: Fetches `1HOUR` bars.
  - `start_mds_stream(&self, symbols: Vec<String>)` / `get_order_book(&self, symbol: &str) -> Option<QfexBookSnapshot>`: WebSocket L2 order book stream.
  - `fetch_last_price(&self, symbol: &str) -> Result<f64>`: Latest mid/close price.
  - `submit_zero_leverage_order(...)`: Enforces `1.0x` zero-leverage notional check.

### 2.2 `cache.rs` — Immutable SQLite `BarCache`
- **Database:** `~/Library/Application Support/us-qfex-trader/bars.sqlite3` (`PRAGMA journal_mode = WAL`).
- **Tables:**
  - `bars (symbol TEXT, tf TEXT, ts INTEGER, o REAL, h REAL, l REAL, c REAL, v REAL, PRIMARY KEY (symbol, tf, ts)) WITHOUT ROWID`
  - `qfex_symbols (symbol TEXT PRIMARY KEY, status TEXT, fetched_at INTEGER)`
  - `active_universe (symbol TEXT PRIMARY KEY, updated_ts INTEGER)`
- **Methods:**
  - `open(path)` / `open_in_memory()`
  - `store(&mut self, symbol: &str, tf: Timeframe, bars: &[Bar]) -> Result<()>`: Uses `ON CONFLICT (symbol, tf, ts) DO NOTHING` — stored candles are **immutable**.
  - `latest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64>`: `MAX(ts)` for delta top-up.
  - `earliest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64>`: `MIN(ts)` for historical backfill.
  - `bar_count(&self, symbol: &str, tf: Timeframe) -> usize`: `COUNT(*)` for `7,200`-bar backfill threshold.
  - `load(&self, symbol: &str, tf: Timeframe, limit: usize) -> Result<Vec<Bar>>`: Loads most recent `limit` bars ascending by `ts`.
  - `save_active_universe(&mut self, symbols: &[String])` / `load_active_universe(&self) -> Result<Vec<String>>`: Persists/loads `active_universe`, filtering out `ANT-USD` and `OMH-USD`.
