//! Pure QFEX 24x7 Market Data Provider for US Equities.
//!
//! Routes US equities and QFEX perpetual stock contracts (`MRNA-USD`, `NVDA-USD`, etc.)
//! strictly to QFEX REST + `wss://mds.qfex.com` (zero Yahoo equity candle fallback), plus
//! Binance/Coinbase for crypto and Treasury.gov/FRED for US Treasury yields.

use anyhow::{Result, bail};
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Mutex;
use tr_core::{AssetClass, Bar, Security, Timeframe};

use crate::bybit::{BybitClient, BybitWsEvent};
use crate::crypto::CryptoProvider;
use crate::qfex::{QfexClient, to_qfex_symbol};
use crate::treasury::TreasuryProvider;
use crate::yahoo::YahooProvider;
use crate::{
    BarCache, LiveFeed, MarketData, NewsItem, OptionChain, OrderBook, Quote, SearchHit, YieldCurves, is_perp,
    perp_needs_server, security,
};

pub const DEFAULT_QFEX_WATCHLIST: [&str; 1] = [crate::bybit::BYBIT_SYMBOL];

fn is_non_us_legacy_symbol(symbol: &str) -> bool {
    let upper = symbol.trim().to_ascii_uppercase();
    upper.starts_with("AU.") || upper.starts_with("AX.") || upper.ends_with(".AX") || upper.ends_with(" AU EQUITY")
}

fn load_configured_watchlist() -> Vec<String> {
    let json_paths = ["trading_system.json", "../../trading_system.json", "../trading_system.json"];
    for path in json_paths {
        if let Ok(content) = std::fs::read_to_string(path)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
            && let Some(arr) = val.get("active_symbols").and_then(|v| v.as_array())
        {
            let syms: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|s| !is_non_us_legacy_symbol(s))
                .map(to_qfex_symbol)
                .collect();
            if !syms.is_empty() {
                return syms;
            }
        }
    }
    DEFAULT_QFEX_WATCHLIST.iter().map(|s| (*s).to_string()).collect()
}

pub struct Markets {
    bybit: BybitClient,
    qfex: QfexClient,
    yahoo: YahooProvider,
    crypto: CryptoProvider,
    treasury: TreasuryProvider,
    name: String,
    cache_path: PathBuf,
    cache: Mutex<Option<BarCache>>,
}

impl Markets {
    pub fn new() -> Result<Self> {
        let bybit = BybitClient::new();
        let qfex = QfexClient::new();
        let yahoo = YahooProvider::new()?;
        let crypto = CryptoProvider::new()?;
        let treasury = TreasuryProvider::new()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            qfex.start_mds_stream(load_configured_watchlist());
        }
        let name = "Bybit BTCUSDT Perpetual (paper-signal mirror)".to_string();
        let cache_path = {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            let dir = if cfg!(target_os = "macos") {
                home.join("Library/Application Support/bybit-btc-trader")
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local/share/bybit-btc-trader"))
            };
            let _ = std::fs::create_dir_all(&dir);
            dir.join("bars.sqlite3")
        };
        let cache = BarCache::open(&cache_path).ok();
        Ok(Self { bybit, qfex, yahoo, crypto, treasury, name, cache_path, cache: Mutex::new(cache) })
    }

    fn cache_load(&self, symbol: &str, tf: Timeframe, limit: usize) -> Vec<Bar> {
        if let Ok(guard) = self.cache.lock()
            && let Some(c) = guard.as_ref()
        {
            let qfex_sym = to_qfex_symbol(symbol);
            if let Ok(bars) = c.load(&qfex_sym, tf, limit)
                && !bars.is_empty()
            {
                return bars;
            }
            if let Ok(bars) = c.load(symbol, tf, limit)
                && !bars.is_empty()
            {
                return bars;
            }
        }
        Vec::new()
    }

    fn cache_store(&self, symbol: &str, tf: Timeframe, bars: &[Bar]) {
        if bars.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.cache.lock()
            && let Some(c) = guard.as_mut()
        {
            let qfex_sym = to_qfex_symbol(symbol);
            let _ = c.store(&qfex_sym, tf, bars);
            let _ = c.store(symbol, tf, bars);
        }
    }
}

fn is_bybit_btc_symbol(symbol: &str) -> bool {
    let normalized = symbol.trim().to_ascii_uppercase();
    normalized == crate::bybit::BYBIT_SYMBOL || normalized == "BTCUSDT CURNcy".to_ascii_uppercase()
}

#[async_trait]
impl MarketData for Markets {
    fn name(&self) -> &str {
        &self.name
    }

    async fn history(&self, symbol: &str, tf: Timeframe, end: Option<i64>, limit: usize) -> Result<Vec<Bar>> {
        if is_bybit_btc_symbol(symbol) {
            // REST is only the recovery/backfill source. Persist the canonical 1m feed
            // before any resampling or caller-visible return so SQLite remains authoritative.
            let bars_1m = self.bybit.fetch_trailing_1m_candles().await?;
            self.cache_store(crate::bybit::BYBIT_SYMBOL, Timeframe::M1, &bars_1m);
            let bars_1m =
                if let Some(end_ts) = end { bars_1m.into_iter().filter(|b| b.ts <= end_ts).collect() } else { bars_1m };
            let bars = tf.resample(&bars_1m);
            return Ok(crate::clip(bars, None, limit));
        }
        if !symbol.eq_ignore_ascii_case(crate::bybit::BYBIT_SYMBOL) {
            bail!("only Bybit BTCUSDT perpetual data is enabled");
        }
        if is_perp(symbol) {
            return Err(perp_needs_server(symbol));
        }
        if is_non_us_legacy_symbol(symbol) {
            bail!(
                "SECURITY RESTRICTION: Non-US legacy symbol '{symbol}' is disabled; this platform trades pure US stocks on QFEX only."
            );
        }

        let sec = security(symbol);
        match sec.class {
            AssetClass::Crypto => return self.crypto.history(&sec, tf, end, limit).await,
            AssetClass::Govt => return self.treasury.history(&sec, tf, end, limit).await,
            AssetClass::Index | AssetClass::Fx | AssetClass::Cmdty => {
                bail!("Yahoo candle history is disabled for '{symbol}'; QFEX does not provide this asset")
            }
            _ => {}
        }

        // Pure QFEX 24x7 US Equities:
        // For configured aggregate intervals, fetch persisted Bybit 1m bars and resample locally.
        let need_1m = matches!(
            tf,
            Timeframe::M1
                | Timeframe::M2
                | Timeframe::M3
                | Timeframe::M4
                | Timeframe::M5
                | Timeframe::M6
                | Timeframe::M7
                | Timeframe::M8
                | Timeframe::M9
                | Timeframe::M14
                | Timeframe::M19
                | Timeframe::M29
                | Timeframe::M44
                | Timeframe::M59
                | Timeframe::H6
        );
        if need_1m {
            let mut all_1m = self.cache_load(symbol, Timeframe::M1, 5000);
            let fetch_limit = (limit.saturating_mul(tf.minutes() as usize)).clamp(100, 1000);

            let fresh = self.qfex.fetch_candles(symbol, "1m", fetch_limit).await.unwrap_or_default();
            if !fresh.is_empty() {
                self.cache_store(symbol, Timeframe::M1, &fresh);
                all_1m.extend(fresh);
                all_1m.sort_by_key(|b| b.ts);
                all_1m.dedup_by_key(|b| b.ts);
            }

            if !all_1m.is_empty() {
                let resampled = tf.resample(&all_1m);
                return Ok(crate::clip(resampled, end, limit));
            }
            bail!("QFEX: no 1m candles returned for '{symbol}' (no Yahoo fallback)");
        }

        if tf == Timeframe::H1 {
            let mut all_1h = self.cache_load(symbol, Timeframe::H1, 5000);
            let fresh = self.qfex.fetch_hourly_history(symbol, limit.min(1000)).await.unwrap_or_default();
            if !fresh.is_empty() {
                self.cache_store(symbol, Timeframe::H1, &fresh);
                all_1h.extend(fresh);
                all_1h.sort_by_key(|b| b.ts);
                all_1h.dedup_by_key(|b| b.ts);
            }
            if !all_1h.is_empty() {
                return Ok(crate::clip(all_1h, end, limit));
            }
            bail!("QFEX: no 1h candles returned for '{symbol}' (no Yahoo fallback)");
        }

        let interval = match tf {
            Timeframe::M1 => "1m",
            Timeframe::M5 => "5m",
            Timeframe::H1 | Timeframe::CustomDaily => "1h",
            _ => "1m",
        };
        if let Ok(bars) = self.qfex.fetch_candles(symbol, interval, limit.min(1000)).await
            && !bars.is_empty()
        {
            return Ok(crate::clip(bars, end, limit));
        }

        bail!("QFEX Market Data: no {interval} candles returned for '{symbol}'")
    }

    async fn quotes(&self, symbols: &[String]) -> Result<Vec<Quote>> {
        let mut out = Vec::new();
        let mut yahoo_macro = Vec::new();
        let mut crypto_syms = Vec::new();
        let now = chrono::Utc::now().timestamp();

        for key in symbols {
            if is_bybit_btc_symbol(key) {
                let (last, prev_close) = self.bybit.fetch_24h_quote().await?;
                // Preserve the exact requested display key (normally `BTCUSDT Curncy`)
                // so the UI can join the quote back to its watchlist row.
                out.push(Quote { symbol: key.clone(), last, prev_close, ts: now, spark: vec![prev_close, last] });
                continue;
            }
            if is_perp(key) || is_non_us_legacy_symbol(key) {
                continue;
            }
            let sec = security(key);
            if sec.class == AssetClass::Crypto {
                crypto_syms.push((key.clone(), sec));
                continue;
            }
            if matches!(sec.class, AssetClass::Equity | AssetClass::Etf) {
                let mut h1 = self.cache_load(key, Timeframe::H1, 25);
                let h1_stale = h1.last().is_none_or(|b| now - b.ts > 3600);
                if (h1.len() < 24 || h1_stale)
                    && let Ok(fresh_1h) = self.qfex.fetch_hourly_history(key, 25).await
                    && !fresh_1h.is_empty()
                {
                    self.cache_store(key, Timeframe::H1, &fresh_1h);
                    h1.extend(fresh_1h);
                    h1.sort_by_key(|b| b.ts);
                    h1.dedup_by_key(|b| b.ts);
                }

                let target_24h_ts = now - 86_400;
                let ref_24h = h1
                    .iter()
                    .find(|b| b.ts >= target_24h_ts)
                    .or_else(|| h1.first())
                    .map(|b| b.open)
                    .filter(|&p| p > 0.0);
                let spark_1h: Vec<f64> = h1.iter().rev().take(24).rev().map(|b| b.close).collect();

                if let Some(snap) = self.qfex.get_order_book(key).await
                    && snap.mid > 0.0
                {
                    let prev_close = ref_24h.unwrap_or(snap.mid);
                    out.push(Quote {
                        symbol: key.clone(),
                        last: snap.mid,
                        prev_close,
                        ts: if snap.ts > 0 { snap.ts } else { now },
                        spark: spark_1h,
                    });
                    continue;
                }
                if let Ok(bars) = self.qfex.fetch_candles(key, "1m", 30).await
                    && let Some(last_bar) = bars.last()
                {
                    self.cache_store(key, Timeframe::M1, &bars);
                    let prev_close =
                        ref_24h.or_else(|| bars.first().map(|b| b.open).filter(|&p| p > 0.0)).unwrap_or(last_bar.open);
                    let spark = if spark_1h.len() >= 2 { spark_1h } else { bars.iter().map(|b| b.close).collect() };
                    out.push(Quote { symbol: key.clone(), last: last_bar.close, prev_close, ts: last_bar.ts, spark });
                }
                // Pure QFEX candles: missing QFEX price data stays missing.
            } else {
                yahoo_macro.push(key.clone());
            }
        }

        if !crypto_syms.is_empty()
            && let Ok(cq) = self.crypto.quotes(&crypto_syms).await
        {
            out.extend(cq);
        }

        if !yahoo_macro.is_empty()
            && let Ok(yq) = self.yahoo.quotes(&yahoo_macro).await
        {
            out.extend(yq);
        }

        Ok(out)
    }

    fn live(&self, symbol: &str, tf: Timeframe) -> Option<LiveFeed> {
        if is_bybit_btc_symbol(symbol) && tf == Timeframe::M1 {
            let client = self.bybit.clone();
            let cache_path = self.cache_path.clone();
            let (tx, rx) = tokio::sync::mpsc::channel(64);
            tokio::spawn(async move {
                let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(128);
                let reader = client.clone();
                tokio::spawn(async move {
                    if let Err(error) = reader.run_public_websocket_persisted(cache_path, event_tx).await {
                        tracing::warn!(%error, "Bybit persisted live feed stopped");
                    }
                });
                while let Some(event) = event_rx.recv().await {
                    if let BybitWsEvent::Kline(bar) = event
                        && tx.send(bar).await.is_err()
                    {
                        break;
                    }
                }
            });
            return Some(rx);
        }
        if is_perp(symbol) || is_non_us_legacy_symbol(symbol) {
            return None;
        }
        let sec = security(symbol);
        if sec.class == AssetClass::Crypto {
            return Some(CryptoProvider::live(&sec, tf));
        }
        if !matches!(sec.class, AssetClass::Equity | AssetClass::Etf) {
            return None;
        }

        let qfex = self.qfex.clone();
        let sym = symbol.to_string();
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
            let mut cur_bucket: Option<i64> = None;
            let mut open = 0.0_f64;
            let mut high = 0.0_f64;
            let mut low = 0.0_f64;
            loop {
                interval.tick().await;
                let Ok(px) = qfex.fetch_last_price(&sym).await else {
                    continue;
                };
                if !px.is_finite() || px <= 0.0 {
                    continue;
                }
                let now = chrono::Utc::now().timestamp();
                let bucket = tf.bucket_start(now);
                if cur_bucket == Some(bucket) {
                    high = high.max(px);
                    low = low.min(px);
                } else {
                    cur_bucket = Some(bucket);
                    open = px;
                    high = px;
                    low = px;
                }
                let bar = Bar { ts: bucket, open, high, low, close: px, volume: 0.0 };
                if tx.send(bar).await.is_err() {
                    break;
                }
            }
        });
        Some(rx)
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let q = query.trim().to_ascii_uppercase();
        if q.is_empty() || !crate::bybit::BYBIT_SYMBOL.contains(&q) {
            return Ok(Vec::new());
        }
        Ok(vec![SearchHit {
            key: crate::bybit::BYBIT_SYMBOL.to_string(),
            name: "BTCUSDT Bybit linear perpetual".to_string(),
            class: AssetClass::Crypto,
            exchange: Some("Bybit".to_string()),
        }])
    }

    async fn news(&self, symbol: Option<&str>) -> Result<Vec<NewsItem>> {
        if symbol.is_some_and(|s| !s.eq_ignore_ascii_case(crate::bybit::BYBIT_SYMBOL)) {
            bail!("only BTCUSDT news is enabled")
        }
        Ok(Vec::new())
    }

    async fn options(&self, symbol: &str, expiration: Option<i64>) -> Result<OptionChain> {
        let _ = expiration;
        bail!("options are not supported for BTCUSDT perpetuals: {symbol}")
    }

    async fn order_book(&self, symbol: &str, depth: usize) -> Result<OrderBook> {
        if symbol.eq_ignore_ascii_case(crate::bybit::BYBIT_SYMBOL) {
            let (bid, ask) =
                self.bybit.best_bid_ask().await.ok_or_else(|| anyhow::anyhow!("waiting for Bybit BTCUSDT BBO"))?;
            return Ok(OrderBook {
                symbol: crate::bybit::BYBIT_SYMBOL.to_string(),
                bids: vec![(bid, 0.0)].into_iter().take(depth.max(1)).collect(),
                asks: vec![(ask, 0.0)].into_iter().take(depth.max(1)).collect(),
                source: "Bybit BTCUSDT BBO".to_string(),
                simulated: false,
            });
        }
        let sec = security(symbol);
        if sec.class == AssetClass::Crypto {
            return self.crypto.order_book(symbol, &sec, depth).await;
        }
        let qfex_sym = to_qfex_symbol(symbol);
        if let Some(snap) = self.qfex.get_order_book(&qfex_sym).await
            && (!snap.bids.is_empty() || !snap.asks.is_empty())
        {
            return Ok(OrderBook {
                symbol: qfex_sym,
                bids: snap.bids.into_iter().take(depth.max(1)).collect(),
                asks: snap.asks.into_iter().take(depth.max(1)).collect(),
                source: "QFEX MDS".to_string(),
                simulated: false,
            });
        }
        bail!("Waiting for live QFEX order-book depth for {qfex_sym}")
    }

    async fn yield_curves(&self) -> Result<YieldCurves> {
        self.treasury.curves().await
    }
}

pub fn key(sec: &Security) -> String {
    sec.key()
}
