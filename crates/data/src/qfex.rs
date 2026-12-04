//! QFEX Exchange REST & Paper-Trading API Client.
//!
//! Fetches 24x7 market data (candles, order book BBO, contracts) from QFEX
//! (`https://api.qfex.com` by default, overridable via `QFEX_API_BASE`) and
//! supports authenticated paper/API order submission with strict zero leverage (1x).

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use tokio_tungstenite::tungstenite::Message;
use tr_core::Bar;

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_QFEX_API_BASE: &str = "https://api.qfex.com";

/// Strict zero-leverage constant: 1.0x (no margin, no borrowing).
pub const STRICT_ZERO_LEVERAGE: f64 = 1.0;

/// Strict initial candle fetch limit: 1,000 candles.
pub const QFEX_INITIAL_CANDLE_LIMIT: usize = 1000;

/// QFEX standard single-stock (equities) taker fee rate: 0.10% (10 bps) per execution.
pub const QFEX_STOCK_TAKER_FEE_RATE: f64 = 0.0010;

/// QFEX standard single-stock (equities) maker fee rate: 0.05% (5 bps) per execution.
pub const QFEX_STOCK_MAKER_FEE_RATE: f64 = 0.0005;

/// Calculates QFEX execution fee for zero-leverage stock trading (no borrowing/margin cost).
pub fn calculate_qfex_execution_fee(notional: f64, is_maker: bool) -> f64 {
    let rate = if is_maker { QFEX_STOCK_MAKER_FEE_RATE } else { QFEX_STOCK_TAKER_FEE_RATE };
    (notional.max(0.0)) * rate
}

/// Normalizes an internal symbol (e.g. `"US.NVDA"`, `"NVDA"`, `"NVDA-USD"`, `"MRNA-USD US Equity"`)
/// into a QFEX perpetual contract symbol (e.g. `"NVDA-USD"`, `"MRNA-USD"`).
pub fn to_qfex_symbol(symbol: &str) -> String {
    let mut s = symbol.trim();
    for suffix in [" US EQUITY", " AU EQUITY", " EQUITY"] {
        if s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
            s = s[..s.len() - suffix.len()].trim();
            break;
        }
    }
    let bare = if s.len() >= 3 && (s[..3].eq_ignore_ascii_case("US.") || s[..3].eq_ignore_ascii_case("AU.")) {
        &s[3..]
    } else {
        s
    };
    let bare = if bare.len() >= 3 && bare[bare.len() - 3..].eq_ignore_ascii_case(".AX") {
        &bare[..bare.len() - 3]
    } else {
        bare
    };
    if bare.contains('-') {
        return bare.to_uppercase();
    }
    format!("{}-USD", bare.to_uppercase())
}

/// Extracts the clean US equity ticker from a QFEX or internal symbol
/// (e.g. `"MRNA-USD"`, `"US.MRNA"`, `"MRNA US Equity"` -> `"MRNA"`).
pub fn from_qfex_symbol(symbol: &str) -> String {
    let qfex = to_qfex_symbol(symbol);
    qfex.strip_suffix("-USD").unwrap_or(&qfex).to_string()
}

/// QFEX API credentials for authenticated endpoints.
#[derive(Clone)]
pub struct QfexCredentials {
    pub public_key: String,
    pub secret_key: String,
}

impl std::fmt::Debug for QfexCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QfexCredentials").field("public_key", &"[REDACTED]").field("secret_key", &"[REDACTED]").finish()
    }
}

impl QfexCredentials {
    pub fn from_env() -> Option<Self> {
        let env_pub = std::env::var("QFEX_API_KEY").ok().filter(|s| !s.trim().is_empty());
        let env_sec = std::env::var("QFEX_API_SECRET").ok().filter(|s| !s.trim().is_empty());
        if let (Some(p), Some(s)) = (env_pub, env_sec) {
            return Some(Self { public_key: p.trim().to_string(), secret_key: s.trim().to_string() });
        }
        #[cfg(target_os = "macos")]
        {
            let pub_k = read_keychain("QFEX_API_KEY")?;
            let sec_k = read_keychain("QFEX_API_SECRET")?;
            Some(Self { public_key: pub_k, secret_key: sec_k })
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// Computes HMAC-SHA256 hex signature over `"{nonce}:{unix_ts}"`.
    pub fn sign(&self, nonce: &str, unix_ts: u64) -> Result<String> {
        let mut mac = HmacSha256::new_from_slice(self.secret_key.as_bytes())
            .context("invalid QFEX_API_SECRET for HMAC-SHA256")?;
        let payload = format!("{nonce}:{unix_ts}");
        mac.update(payload.as_bytes());
        let bytes = mac.finalize().into_bytes();
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// Live order book / BBO snapshot from `wss://mds.qfex.com`.
#[derive(Debug, Clone, Default)]
pub struct QfexBookSnapshot {
    pub bids: Vec<(f64, f64)>,
    pub asks: Vec<(f64, f64)>,
    pub mid: f64,
    pub ts: i64,
}

/// Parses `Retry-After` header seconds or computes exponential backoff (`1s, 2s, 4s...`).
pub fn parse_retry_after(header_val: Option<&str>, attempt: u32) -> Duration {
    if let Some(raw) = header_val
        && let Ok(secs) = raw.trim().parse::<u64>()
    {
        return Duration::from_secs(secs.clamp(1, 60));
    }
    Duration::from_secs(1u64 << attempt.min(5))
}

/// QFEX REST & WebSocket API client for 24x7 market data and zero-leverage paper order routing.
#[derive(Debug, Clone)]
pub struct QfexClient {
    http: Client,
    base_url: String,
    creds: Option<QfexCredentials>,
    paper_only: bool,
    books: Arc<RwLock<HashMap<String, QfexBookSnapshot>>>,
    last_request_at: Arc<tokio::sync::Mutex<Option<tokio::time::Instant>>>,
    min_request_spacing: Duration,
}

impl Default for QfexClient {
    fn default() -> Self {
        Self::new()
    }
}

impl QfexClient {
    pub fn new() -> Self {
        let base_url = std::env::var("QFEX_API_BASE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_QFEX_API_BASE.to_string())
            .trim_end_matches('/')
            .to_string();
        let http = Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("US-QFEX-Alpha-Momentum-Trader/0.1")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            base_url,
            creds: QfexCredentials::from_env(),
            paper_only: false,
            books: Arc::new(RwLock::new(HashMap::new())),
            last_request_at: Arc::new(tokio::sync::Mutex::new(None)),
            min_request_spacing: Duration::from_secs(1),
        }
    }

    /// Configures this client to always simulate local paper fills in `submit_zero_leverage_order`
    /// instead of posting live orders to QFEX, even when API credentials are present.
    pub fn with_paper_only(mut self, paper_only: bool) -> Self {
        self.paper_only = paper_only;
        self
    }

    async fn pace_request(&self) {
        let mut guard = self.last_request_at.lock().await;
        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            if elapsed < self.min_request_spacing {
                tokio::time::sleep(self.min_request_spacing - elapsed).await;
            }
        }
        *guard = Some(tokio::time::Instant::now());
    }

    async fn send_get_with_retry(&self, url: &str, query: &[(&str, &str)]) -> Result<reqwest::Response> {
        const MAX_RETRIES: u32 = 3;
        for attempt in 0..=MAX_RETRIES {
            self.pace_request().await;
            let mut req = self.http.get(url);
            if !query.is_empty() {
                req = req.query(query);
            }
            let resp = self.apply_auth(req)?.send().await.with_context(|| format!("QFEX GET {url} failed"))?;
            if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < MAX_RETRIES {
                let retry_after = resp.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok());
                let wait = parse_retry_after(retry_after, attempt);
                tracing::warn!(attempt, wait_secs = wait.as_secs(), url, "QFEX 429 rate-limited; backing off");
                tokio::time::sleep(wait).await;
                continue;
            }
            return Ok(resp);
        }
        bail!("QFEX GET {url} exhausted retries after 429")
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_credentials(&self) -> bool {
        self.creds.is_some()
    }

    /// Returns the currently listed QFEX single-stock symbols. The endpoint is
    /// intentionally parsed defensively because QFEX may return either a flat
    /// array or an object containing `symbols`, `instruments`, or `data`.
    pub async fn fetch_single_stock_symbols(&self) -> Result<Vec<String>> {
        let mut value: Option<Value> = None;
        let mut last_error = None;
        for path in [
            "/refdata",
            "/symbols",
            "/instruments",
            "/markets",
            "/contracts",
            "/v1/instruments",
            "/v1/markets",
            "/v1/contracts",
            "/api/v1/instruments",
        ] {
            let req = self.http.get(format!("{}{}", self.base_url, path));
            match self.apply_auth(req)?.send().await {
                Ok(res) if res.status().is_success() => {
                    value = Some(res.json().await?);
                    break;
                }
                Ok(res) => last_error = Some(anyhow::anyhow!("{} returned {}", path, res.status())),
                Err(e) => last_error = Some(e.into()),
            }
        }
        let value =
            value.ok_or_else(|| last_error.unwrap_or_else(|| anyhow::anyhow!("QFEX instrument list unavailable")))?;
        if let Some(items) = value.get("data").and_then(Value::as_array) {
            let mut active: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    (obj.get("status").and_then(Value::as_str) == Some("ACTIVE"))
                        .then(|| obj.get("symbol").and_then(Value::as_str).map(to_qfex_symbol))?
                })
                .collect();
            active.sort();
            active.dedup();
            let non_stocks = [
                "CL-USD",
                "NATGAS-USD",
                "GOLD-USD",
                "SILVER-USD",
                "URANIUM-USD",
                "COPPER-USD",
                "US100-USD",
                "US500-USD",
                "NIKKEI-USD",
                "HSI-USD",
                "TAIEX-USD",
                "AUD-USD",
                "EUR-USD",
                "GBP-USD",
                "USD-JPY",
                "XLF-USD",
                "XLE-USD",
                "ASHR-USD",
                "SMH-USD",
                "COPX-USD",
                "TLT-USD",
                "ZROZ-USD",
                "BITU-USD",
                "SOXS-USD",
                "UVXY-USD",
                "FXF-USD",
                "EWZ-USD",
                "NIFTY-USD",
                "BRENT-USD",
            ];
            let stocks: Vec<String> =
                active.into_iter().filter(|s| s.ends_with("-USD") && !non_stocks.contains(&s.as_str())).collect();
            tracing::info!(count = stocks.len(), "QFEX ACTIVE single-stock universe fetched");
            return Ok(stocks);
        }
        let mut out = Vec::new();
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Array(a) => {
                    for x in a {
                        walk(x, out);
                    }
                }
                Value::Object(m) => {
                    if m.contains_key("symbol")
                        && let Some(class) = m.get("asset_class").or_else(|| m.get("kind"))
                        && class.as_str().is_some_and(|s| {
                            !s.to_ascii_lowercase().contains("stock") && !s.to_ascii_lowercase().contains("equity")
                        })
                    {
                        return;
                    }
                    for key in ["symbol", "ticker", "code"] {
                        if let Some(s) = m.get(key).and_then(Value::as_str) {
                            out.push(to_qfex_symbol(s));
                            return;
                        }
                    }
                    for key in ["symbols", "instruments", "data", "results"] {
                        if let Some(x) = m.get(key) {
                            walk(x, out);
                        }
                    }
                }
                Value::String(s) => out.push(to_qfex_symbol(s)),
                _ => {}
            }
        }
        walk(&value, &mut out);
        out.sort();
        out.dedup();
        let non_stocks = [
            "CL-USD",
            "NATGAS-USD",
            "GOLD-USD",
            "SILVER-USD",
            "URANIUM-USD",
            "COPPER-USD",
            "US100-USD",
            "US500-USD",
            "NIKKEI-USD",
            "HSI-USD",
            "TAIEX-USD",
            "AUD-USD",
            "EUR-USD",
            "GBP-USD",
            "USD-JPY",
            "XLF-USD",
            "XLE-USD",
            "ASHR-USD",
            "SPY-USD",
            "SMH-USD",
            "COPX-USD",
            "USDE-USD",
            "TLT-USD",
            "ZROZ-USD",
            "BITU-USD",
            "SOXS-USD",
            "UVXY-USD",
            "FXF-USD",
            "BUG-USD",
            "EWZ-USD",
            "NIFTY-USD",
            "BRENT-USD",
        ];
        let stocks: Vec<String> = out
            .into_iter()
            .filter(|s| s.ends_with("-USD") && !s.contains(':') && !non_stocks.contains(&s.as_str()))
            .collect();
        tracing::info!(count = stocks.len(), "QFEX single-stock universe fetched");
        Ok(stocks)
    }

    pub fn set_credentials(&mut self, public_key: &str, secret_key: &str) {
        let pub_k = public_key.trim();
        let sec_k = secret_key.trim();
        if pub_k.is_empty() || sec_k.is_empty() {
            self.creds = None;
        } else {
            #[cfg(target_os = "macos")]
            {
                write_keychain("QFEX_API_KEY", pub_k);
                write_keychain("QFEX_API_SECRET", sec_k);
            }
            self.creds = Some(QfexCredentials { public_key: pub_k.to_string(), secret_key: sec_k.to_string() });
        }
    }

    /// Attaches QFEX-compliant HMAC-SHA256 authentication headers to a request builder
    /// when `QFEX_API_KEY` and `QFEX_API_SECRET` are configured.
    fn apply_auth(&self, req: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder> {
        let Some(creds) = &self.creds else {
            return Ok(req);
        };
        let unix_ts = unix_now();
        let nonce = format!("{unix_ts:x}{:08x}", unix_ts.wrapping_mul(2654435761) & 0xffff_ffff);
        let signature = creds.sign(&nonce, unix_ts)?;
        Ok(req
            .header("x-qfex-public-key", &creds.public_key)
            .header("x-qfex-hmac-signature", &signature)
            .header("x-qfex-nonce", &nonce)
            .header("x-qfex-timestamp", unix_ts.to_string()))
    }

    /// Fetches 1-hour (or specified interval) candles from QFEX `/candles` endpoint.
    pub async fn fetch_hourly_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>> {
        self.fetch_candles(symbol, "1h", limit).await
    }

    /// Fetches OHLCV candles from QFEX REST API (`GET /candles/{symbol}`).
    /// For 2m..9m (except native 5m), fetches 1MIN candles and resamples locally.
    /// Fetches `1MIN` candles for `symbol` between `from_ts` and `to_ts` (Unix seconds).
    pub async fn fetch_1m_candles_range(&self, symbol: &str, from_ts: i64, to_ts: i64) -> Result<Vec<Bar>> {
        let qfex_sym = to_qfex_symbol(symbol);
        let url = format!("{}/candles/{}", self.base_url, qfex_sym);
        let from_iso = chrono::DateTime::from_timestamp(from_ts, 0)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let to_iso = chrono::DateTime::from_timestamp(to_ts, 0)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let resp = self
            .send_get_with_retry(
                &url,
                &[("resolution", "1MIN"), ("fromISO", from_iso.as_str()), ("toISO", to_iso.as_str())],
            )
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("QFEX /candles returned {status} for {qfex_sym}: {body}");
        }
        let json: serde_json::Value = resp.json().await.context("QFEX /candles invalid JSON")?;
        let mut bars = parse_qfex_candles(&json);
        bars.sort_by_key(|b| b.ts);
        bars.dedup_by_key(|b| b.ts);
        Ok(bars)
    }

    pub async fn fetch_candles(&self, symbol: &str, interval: &str, limit: usize) -> Result<Vec<Bar>> {
        let qfex_sym = to_qfex_symbol(symbol);
        let url = format!("{}/candles/{}", self.base_url, qfex_sym);
        let resample_tf: Option<tr_core::Timeframe> = match interval {
            "2m" | "2MIN" => Some(tr_core::Timeframe::M2),
            "3m" | "3MIN" => Some(tr_core::Timeframe::M3),
            "4m" | "4MIN" => Some(tr_core::Timeframe::M4),
            "6m" | "6MIN" => Some(tr_core::Timeframe::M6),
            "7m" | "7MIN" => Some(tr_core::Timeframe::M7),
            "8m" | "8MIN" => Some(tr_core::Timeframe::M8),
            "9m" | "9MIN" => Some(tr_core::Timeframe::M9),
            _ => None,
        };
        let raw_limit = if let Some(tf) = resample_tf {
            (limit.saturating_mul(tf.minutes() as usize)).min(QFEX_INITIAL_CANDLE_LIMIT)
        } else {
            limit.min(QFEX_INITIAL_CANDLE_LIMIT)
        };
        let capped_limit = raw_limit.max(1) as i64;
        let (resolution, step_secs): (&str, i64) = match interval {
            "1m" | "1MIN" | "2m" | "2MIN" | "3m" | "3MIN" | "4m" | "4MIN" | "6m" | "6MIN" | "7m" | "7MIN" | "8m"
            | "8MIN" | "9m" | "9MIN" => ("1MIN", 60),
            "5m" | "5MIN" => ("5MIN", 300),
            "15m" | "15MIN" => ("15MIN", 900),
            "4h" | "4HOUR" => ("4HOUR", 14_400),
            "1d" | "1DAY" => ("1DAY", 86_400),
            _ => ("1HOUR", 3600),
        };
        let to_dt = chrono::Utc::now();
        let from_dt = to_dt - chrono::Duration::seconds(capped_limit * step_secs);
        let from_iso = from_dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let to_iso = to_dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let resp = self
            .send_get_with_retry(
                &url,
                &[("resolution", resolution), ("fromISO", from_iso.as_str()), ("toISO", to_iso.as_str())],
            )
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("QFEX /candles returned {status} for {qfex_sym}: {body}");
        }

        let json: serde_json::Value = resp.json().await.context("QFEX /candles invalid JSON")?;
        let mut bars = parse_qfex_candles(&json);
        bars.sort_by_key(|b| b.ts);
        bars.dedup_by_key(|b| b.ts);
        if let Some(tf) = resample_tf {
            bars = tf.resample(&bars);
            if bars.len() > limit {
                bars.drain(..bars.len() - limit);
            }
        }
        Ok(bars)
    }

    /// Spawns a background WebSocket task to `wss://mds.qfex.com` subscribing to
    /// `bbo`, `level2`, `market_stats`, and `trade` for all given symbols.
    pub fn start_mds_stream(&self, symbols: Vec<String>) {
        let qfex_syms: Vec<String> = symbols.into_iter().map(|s| to_qfex_symbol(&s)).collect();
        if qfex_syms.is_empty() {
            return;
        }
        let books = Arc::clone(&self.books);
        tokio::spawn(async move {
            let sub_msg = serde_json::json!({
                "type": "subscribe",
                "channels": ["bbo", "level2", "market_stats", "trade"],
                "symbols": qfex_syms,
            })
            .to_string();
            loop {
                if let Ok((ws, _)) = tokio_tungstenite::connect_async("wss://mds.qfex.com").await {
                    let (mut write, mut read) = ws.split();
                    if write.send(Message::Text(sub_msg.clone().into())).await.is_ok() {
                        while let Some(Ok(msg)) = read.next().await {
                            if let Message::Text(txt) = msg
                                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt)
                            {
                                apply_mds_message(&books, &v).await;
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }

    /// Returns the latest live order book / BBO snapshot from `wss://mds.qfex.com` if available.
    pub async fn get_order_book(&self, symbol: &str) -> Option<QfexBookSnapshot> {
        let key = to_qfex_symbol(symbol);
        self.books.read().await.get(&key).cloned()
    }

    /// Fetches the latest price from live `wss://mds.qfex.com` BBO/orderbook first,
    /// falling back to QFEX's most recent `1MIN` candle.
    pub async fn fetch_last_price(&self, symbol: &str) -> Result<f64> {
        let key = to_qfex_symbol(symbol);
        if let Some(snap) = self.books.read().await.get(&key)
            && snap.mid > 0.0
        {
            return Ok(snap.mid);
        }
        let bars = self.fetch_candles(symbol, "1m", 2).await?;
        bars.last().map(|b| b.close).context("QFEX /candles returned no bars for last price")
    }

    /// Submits a paper/API order to QFEX with **strict zero leverage (1x)**.
    /// Rejects any order whose leverage != 1.0 or notional > available_cash.
    pub async fn submit_zero_leverage_order(
        &self,
        symbol: &str,
        side: &str,
        quantity: f64,
        price: f64,
        available_cash: f64,
    ) -> Result<QfexOrderAck> {
        if quantity <= 0.0 || !quantity.is_finite() {
            bail!("invalid order quantity: {quantity}");
        }
        if price <= 0.0 || !price.is_finite() {
            bail!("invalid order price: {price}");
        }
        let notional = quantity * price;
        if notional > available_cash + 1e-6 {
            bail!(
                "STRICT ZERO LEVERAGE VIOLATION: order notional ${notional:.2} exceeds available cash ${available_cash:.2}"
            );
        }

        let qfex_sym = to_qfex_symbol(symbol);
        if self.paper_only || self.creds.is_none() {
            // Local paper trading or no API keys configured: return local paper-fill acknowledgement.
            return Ok(QfexOrderAck {
                order_id: format!("paper-{}-{}", qfex_sym, unix_now()),
                symbol: qfex_sym,
                side: side.to_uppercase(),
                quantity,
                price,
                leverage: STRICT_ZERO_LEVERAGE,
                status: "PAPER_FILLED".to_string(),
            });
        }

        let unix_ts = unix_now();
        let url = format!("{}/orders", self.base_url);
        let body = serde_json::json!({
            "symbol": qfex_sym,
            "side": side.to_uppercase(),
            "type": "MARKET",
            "quantity": quantity,
            "leverage": STRICT_ZERO_LEVERAGE,
            "reduce_only": false,
        });
        let req = self.http.post(&url).json(&body);
        let resp =
            self.apply_auth(req)?.send().await.with_context(|| format!("QFEX POST /orders failed for {qfex_sym}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            bail!("QFEX /orders returned {status} for {qfex_sym}: {err_body}");
        }

        let ack: QfexOrderAck = resp.json().await.unwrap_or(QfexOrderAck {
            order_id: format!("qfex-{unix_ts}"),
            symbol: qfex_sym,
            side: side.to_uppercase(),
            quantity,
            price,
            leverage: STRICT_ZERO_LEVERAGE,
            status: "SUBMITTED".to_string(),
        });
        Ok(ack)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QfexOrderAck {
    pub order_id: String,
    pub symbol: String,
    pub side: String,
    pub quantity: f64,
    pub price: f64,
    pub leverage: f64,
    pub status: String,
}

#[cfg(target_os = "macos")]
fn read_keychain(service: &str) -> Option<String> {
    let out =
        std::process::Command::new("security").args(["find-generic-password", "-s", service, "-w"]).output().ok()?;
    if out.status.success() {
        let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !val.is_empty() {
            return Some(val);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn write_keychain(service: &str, value: &str) {
    let _ = std::process::Command::new("security")
        .args(["add-generic-password", "-U", "-a", "us-qfex-trader", "-s", service, "-w", value])
        .output();
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn parse_qfex_candles(json: &serde_json::Value) -> Vec<Bar> {
    let arr = json
        .as_array()
        .or_else(|| json.get("candles").and_then(|v| v.as_array()))
        .or_else(|| json.get("data").and_then(|v| v.as_array()));
    let Some(items) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let ts = item
                .get("startedAt")
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp())
                .or_else(|| {
                    let ts_raw = item
                        .get("ts")
                        .or_else(|| item.get("t"))
                        .or_else(|| item.get("timestamp"))
                        .and_then(|v| v.as_i64())?;
                    Some(if ts_raw > 10_000_000_000 { ts_raw / 1000 } else { ts_raw })
                })?;
            let open = as_f64(item.get("open").or_else(|| item.get("o"))?)?;
            let high = as_f64(item.get("high").or_else(|| item.get("h"))?)?;
            let low = as_f64(item.get("low").or_else(|| item.get("l"))?)?;
            let close = as_f64(item.get("close").or_else(|| item.get("c"))?)?;
            let volume = item
                .get("usdVolume")
                .or_else(|| item.get("baseTokenVolume"))
                .or_else(|| item.get("volume"))
                .or_else(|| item.get("v"))
                .and_then(as_f64)
                .unwrap_or(0.0);
            Some(Bar { ts, open, high, low, close, volume })
        })
        .collect()
}

async fn apply_mds_message(books: &Arc<RwLock<HashMap<String, QfexBookSnapshot>>>, v: &serde_json::Value) {
    let Some(sym) = v.get("symbol").or_else(|| v.get("ticker")).and_then(|s| s.as_str()) else {
        return;
    };
    let key = to_qfex_symbol(sym);
    let msg_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let mut guard = books.write().await;
    let entry = guard.entry(key).or_default();

    let bids = extract_book_levels(v, "bid").or_else(|| extract_book_levels(v, "bids"));
    let asks = extract_book_levels(v, "ask").or_else(|| extract_book_levels(v, "asks"));

    // Preserve deep level2 book; only overwrite from level2 or if empty.
    if let Some(b) = bids
        && !b.is_empty()
        && (msg_type == "level2" || entry.bids.is_empty())
    {
        entry.bids = b;
    }
    if let Some(a) = asks
        && !a.is_empty()
        && (msg_type == "level2" || entry.asks.is_empty())
    {
        entry.asks = a;
    }
    if msg_type == "market_stats"
        && let Some(bbo) = v.get("bbos").and_then(|x| x.as_array()).and_then(|a| a.first())
    {
        if entry.bids.is_empty()
            && let Some(b) = extract_book_levels(bbo, "bid")
        {
            entry.bids = b;
        }
        if entry.asks.is_empty()
            && let Some(a) = extract_book_levels(bbo, "ask")
        {
            entry.asks = a;
        }
        if let Some(px) = extract_bbo_mid(bbo) {
            entry.mid = px;
        }
    }
    if let Some(px) = extract_bbo_mid(v) {
        entry.mid = px;
    }
    entry.ts = chrono::Utc::now().timestamp();
}

fn extract_book_levels(json: &serde_json::Value, side: &str) -> Option<Vec<(f64, f64)>> {
    let arr = json.get(side)?.as_array()?;
    let mut levels = Vec::with_capacity(arr.len());
    for lvl in arr {
        let price = lvl.get(0).or_else(|| lvl.get("price")).and_then(as_f64);
        let size = lvl
            .get(1)
            .or_else(|| lvl.get("size"))
            .or_else(|| lvl.get("qty"))
            .or_else(|| lvl.get("quantity"))
            .and_then(as_f64)
            .unwrap_or(0.0);
        if let Some(p) = price
            && p > 0.0
        {
            levels.push((p, size.max(0.0)));
        }
    }
    Some(levels)
}

fn extract_bbo_mid(json: &serde_json::Value) -> Option<f64> {
    if let Some(px) = json
        .get("mark_price")
        .or_else(|| json.get("last"))
        .or_else(|| json.get("price"))
        .and_then(as_f64)
        .filter(|&p| p > 0.0)
    {
        return Some(px);
    }
    if let Some(px) = json
        .get("mark_prices")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|m| m.get("price"))
        .and_then(as_f64)
        .filter(|&p| p > 0.0)
    {
        return Some(px);
    }
    let best_bid = json
        .get("bid")
        .or_else(|| json.get("bids"))
        .and_then(|b| b.as_array())
        .and_then(|a| a.first())
        .and_then(|lvl| lvl.get(0).or_else(|| lvl.get("price")))
        .and_then(as_f64);
    let best_ask = json
        .get("ask")
        .or_else(|| json.get("asks"))
        .and_then(|b| b.as_array())
        .and_then(|a| a.first())
        .and_then(|lvl| lvl.get(0).or_else(|| lvl.get("price")))
        .and_then(as_f64);
    match (best_bid, best_ask) {
        (Some(b), Some(a)) if b > 0.0 && a > 0.0 => Some((b + a) * 0.5),
        (Some(b), None) if b > 0.0 => Some(b),
        (None, Some(a)) if a > 0.0 => Some(a),
        _ => None,
    }
}

fn as_f64(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_normalization() {
        assert_eq!(to_qfex_symbol("US.NVDA"), "NVDA-USD");
        assert_eq!(to_qfex_symbol("NVDA"), "NVDA-USD");
        assert_eq!(to_qfex_symbol("AAPL-USD"), "AAPL-USD");
        assert_eq!(to_qfex_symbol("AU.CSL"), "CSL-USD");
    }

    #[test]
    fn hmac_signing_deterministic() {
        let creds =
            QfexCredentials { public_key: "qfex_pub_test".to_string(), secret_key: "qfex_sec_test".to_string() };
        let sig1 = creds.sign("abc123", 1700000000).unwrap();
        let sig2 = creds.sign("abc123", 1700000000).unwrap();
        assert_eq!(sig1, sig2);
        assert_eq!(sig1.len(), 64);
    }

    #[tokio::test]
    async fn zero_leverage_rejects_oversized_order() {
        let client = QfexClient::new();
        let err = client.submit_zero_leverage_order("NVDA-USD", "BUY", 10.0, 150.0, 1000.0).await;
        assert!(err.is_err());
        assert!(err.unwrap_err().to_string().contains("STRICT ZERO LEVERAGE VIOLATION"));
    }

    #[tokio::test]
    async fn paper_only_simulates_local_fill_even_with_credentials() {
        let mut client = QfexClient::new().with_paper_only(true);
        client.creds =
            Some(QfexCredentials { public_key: "qfex_pub_test".to_string(), secret_key: "qfex_sec_test".to_string() });
        let ack = client.submit_zero_leverage_order("CRWV-USD", "BUY", 1.5, 50.0, 100.0).await.unwrap();
        assert_eq!(ack.status, "PAPER_FILLED");
        assert_eq!(ack.symbol, "CRWV-USD");
        assert_eq!(ack.side, "BUY");
        assert_eq!(ack.quantity, 1.5);
    }

    #[test]
    fn extract_book_levels_parses_array_and_object_levels() {
        let payload = serde_json::json!({
            "bids": [[100.5, 2.0], ["99.5", "3.5"], [0.0, 1.0]],
            "asks": [{"price": 101.0, "size": 4.0}, {"price": "102.0", "qty": "5.5"}]
        });
        let bids = extract_book_levels(&payload, "bids").unwrap();
        assert_eq!(bids, vec![(100.5, 2.0), (99.5, 3.5)]);
        let asks = extract_book_levels(&payload, "asks").unwrap();
        assert_eq!(asks, vec![(101.0, 4.0), (102.0, 5.5)]);
        assert!(extract_book_levels(&payload, "missing").is_none());
    }

    #[tokio::test]
    async fn mds_messages_populate_singular_bid_ask_and_preserve_level2_depth() {
        let books = Arc::new(RwLock::new(HashMap::new()));
        let level2 = serde_json::json!({
            "type": "level2",
            "symbol": "NVDA-USD",
            "bid": [["151.67", "1.648"], ["151.66", "1.204"]],
            "ask": [["151.68", "3.914"], ["151.69", "5.0"]]
        });
        apply_mds_message(&books, &level2).await;

        let bbo = serde_json::json!({
            "type": "bbo",
            "symbol": "NVDA-USD",
            "bid": [["151.70", "2.0"]],
            "ask": [["151.72", "2.0"]]
        });
        apply_mds_message(&books, &bbo).await;

        let guard = books.read().await;
        let snap = guard.get("NVDA-USD").unwrap();
        assert_eq!(snap.bids.len(), 2, "bbo must not wipe level2 depth");
        assert!((snap.mid - 151.71).abs() < 1e-9);
    }

    #[test]
    fn parse_retry_after_and_exponential_backoff() {
        assert_eq!(parse_retry_after(Some("7"), 0), Duration::from_secs(7));
        assert_eq!(parse_retry_after(Some("120"), 0), Duration::from_secs(60));
        assert_eq!(parse_retry_after(None, 0), Duration::from_secs(1));
        assert_eq!(parse_retry_after(None, 1), Duration::from_secs(2));
        assert_eq!(parse_retry_after(None, 2), Duration::from_secs(4));
    }

    #[tokio::test]
    async fn qfex_one_second_request_pacing() {
        let client = QfexClient::new();
        let t0 = tokio::time::Instant::now();
        client.pace_request().await;
        client.pace_request().await;
        assert!(t0.elapsed() >= Duration::from_millis(950));
    }
}
