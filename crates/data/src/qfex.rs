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
    let trimmed = symbol
        .trim()
        .strip_suffix(" US Equity")
        .or_else(|| symbol.trim().strip_suffix(" AU Equity"))
        .or_else(|| symbol.trim().strip_suffix(" Equity"))
        .unwrap_or(symbol.trim())
        .trim();
    let bare = trimmed
        .strip_prefix("US.")
        .or_else(|| trimmed.strip_prefix("AU."))
        .unwrap_or(trimmed);
    let bare = bare.strip_suffix(".AX").unwrap_or(bare);
    if bare.contains('-') {
        return bare.to_uppercase();
    }
    format!("{}-USD", bare.to_uppercase())
}

/// QFEX API credentials for authenticated endpoints.
#[derive(Debug, Clone)]
pub struct QfexCredentials {
    pub public_key: String,
    pub secret_key: String,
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
            return Some(Self { public_key: pub_k, secret_key: sec_k });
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

/// QFEX REST & WebSocket API client for 24x7 market data and zero-leverage paper order routing.
#[derive(Debug, Clone)]
pub struct QfexClient {
    http: Client,
    base_url: String,
    creds: Option<QfexCredentials>,
    books: Arc<RwLock<HashMap<String, QfexBookSnapshot>>>,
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
            books: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn has_credentials(&self) -> bool {
        self.creds.is_some()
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
    pub async fn fetch_candles(&self, symbol: &str, interval: &str, limit: usize) -> Result<Vec<Bar>> {
        let qfex_sym = to_qfex_symbol(symbol);
        let url = format!("{}/candles/{}", self.base_url, qfex_sym);
        let capped_limit = limit.min(QFEX_INITIAL_CANDLE_LIMIT).max(1) as i64;
        let (resolution, step_secs): (&str, i64) = match interval {
            "1m" | "1MIN" => ("1MIN", 60),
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
        let req = self.http.get(&url).query(&[
            ("resolution", resolution),
            ("fromISO", from_iso.as_str()),
            ("toISO", to_iso.as_str()),
        ]);
        let resp = self
            .apply_auth(req)?
            .send()
            .await
            .with_context(|| format!("QFEX GET /candles failed for {qfex_sym}"))?;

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

    /// Spawns a background WebSocket task to `wss://mds.qfex.com` subscribing to
    /// `orderbook`, `bbo`, and `market_stats` for all given symbols.
    pub fn start_mds_stream(&self, symbols: Vec<String>) {
        let qfex_syms: Vec<String> = symbols.into_iter().map(|s| to_qfex_symbol(&s)).collect();
        if qfex_syms.is_empty() {
            return;
        }
        let books = Arc::clone(&self.books);
        tokio::spawn(async move {
            let sub_msg = serde_json::json!({
                "type": "subscribe",
                "channels": ["orderbook", "bbo", "market_stats", "trades"],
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
                                && let Some(sym) = v.get("symbol").or_else(|| v.get("ticker")).and_then(|s| s.as_str())
                            {
                                let key = to_qfex_symbol(sym);
                                let mut guard = books.write().await;
                                let entry = guard.entry(key).or_default();
                                if let Some(bids) = extract_book_levels(&v, "bids") {
                                    entry.bids = bids;
                                }
                                if let Some(asks) = extract_book_levels(&v, "asks") {
                                    entry.asks = asks;
                                }
                                if let Some(px) = extract_bbo_mid(&v) {
                                    entry.mid = px;
                                }
                                entry.ts = chrono::Utc::now().timestamp();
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
        bars.last()
            .map(|b| b.close)
            .context("QFEX /candles returned no bars for last price")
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
        let Some(_creds) = &self.creds else {
            // No API keys configured: return local paper-fill acknowledgement.
            return Ok(QfexOrderAck {
                order_id: format!("paper-{}-{}", qfex_sym, unix_now()),
                symbol: qfex_sym,
                side: side.to_uppercase(),
                quantity,
                price,
                leverage: STRICT_ZERO_LEVERAGE,
                status: "PAPER_FILLED".to_string(),
            });
        };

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
        let resp = self
            .apply_auth(req)?
            .send()
            .await
            .with_context(|| format!("QFEX POST /orders failed for {qfex_sym}"))?;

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
    let out = std::process::Command::new("security")
        .args(["find-generic-password", "-s", service, "-w"])
        .output()
        .ok()?;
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
    if let Some(px) = json.get("mark_price").or_else(|| json.get("last")).and_then(as_f64) {
        return Some(px);
    }
    let best_bid = json
        .get("bids")
        .and_then(|b| b.as_array())
        .and_then(|a| a.first())
        .and_then(|lvl| lvl.get(0).or_else(|| lvl.get("price")))
        .and_then(as_f64);
    let best_ask = json
        .get("asks")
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
        let creds = QfexCredentials {
            public_key: "qfex_pub_test".to_string(),
            secret_key: "qfex_sec_test".to_string(),
        };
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
}
