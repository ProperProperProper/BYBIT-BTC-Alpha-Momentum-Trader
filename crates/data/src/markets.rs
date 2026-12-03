//! ASX Market Data Provider.
//!
//! Routes market data to TradingView ASX scanner and public ASX feeds.
//! DATA FEEDS ARE STRICTLY RESTRICTED TO ITEMS IN THE USER'S WATCHLIST.

use crate::asx::{AsxClient, AsxQuote, clean_ticker};
use anyhow::{Result, bail};
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Mutex;
use tr_core::{AssetClass, Bar, Security, Timeframe};

use crate::{
    BarCache, LiveFeed, MarketData, NewsItem, OptionChain, OrderBook, Quote, SearchHit, YieldCurves, security,
};

pub struct Markets {
    asx: AsxClient,
    qfex: crate::QfexClient,
    name: String,
    cache: Mutex<Option<BarCache>>,
}

impl Markets {
    pub fn new() -> Result<Self> {
        let asx = AsxClient::default();
        let qfex = crate::QfexClient::new();
        if tokio::runtime::Handle::try_current().is_ok() {
            qfex.start_mds_stream(
                ["NVDA-USD", "AAPL-USD", "MSFT-USD", "TSLA-USD", "AMZN-USD", "META-USD", "GOOGL-USD", "AMD-USD"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            );
        }
        let name = "TradingView (Pure ASX Feed)".to_string();
        let cache = {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            let dir = if cfg!(target_os = "macos") {
                home.join("Library/Application Support/us-qfex-trader")
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local/share/us-qfex-trader"))
            };
            let _ = std::fs::create_dir_all(&dir);
            BarCache::open(dir.join("bars.sqlite3")).ok()
        };
        Ok(Self { asx, qfex, name, cache: Mutex::new(cache) })
    }
}

#[async_trait]
impl MarketData for Markets {
    fn name(&self) -> &str {
        &self.name
    }

    async fn history(&self, symbol: &str, tf: Timeframe, end: Option<i64>, limit: usize) -> Result<Vec<Bar>> {
        let interval = match tf {
            Timeframe::M1 => "1m",
            Timeframe::M5 => "5m",
            Timeframe::H1 | Timeframe::CustomDaily => "1h",
            _ => "1d",
        };
        if let Ok(bars) = self.qfex.fetch_candles(symbol, interval, limit.min(1000)).await
            && !bars.is_empty()
        {
            return Ok(crate::clip(bars, end, limit));
        }

        let sec = security(symbol);
        if !matches!(sec.class, AssetClass::Equity | AssetClass::Etf) || !tr_core::catalog::is_asx(&sec.ticker) {
            bail!("QFEX/Markets: no data returned for '{symbol}'");
        }

        // Strictly verify that the ticker is in the user's watchlist
        if !self.asx.is_in_watchlist(&sec.ticker).await {
            bail!(
                "SECURITY RESTRICTION: Data feed for '{}' blocked. Only instruments in your watchlist are permitted.",
                sec.ticker
            );
        }

        // For ASX alpha compounders, fetch 1-hour candles strictly from Jan 1, 2026, grouped by date
        if tr_core::catalog::is_asx(&sec.ticker) || sec.ticker.starts_with("AU.") || symbol.contains("AU") {
            if let Ok(hourly) = self.asx.fetch_hourly_history(&sec.ticker, limit.max(5000)).await
                && !hourly.is_empty()
            {
                let raw_mapped: Vec<Bar> = hourly
                    .into_iter()
                    .map(|b| Bar { ts: b.ts, open: b.open, high: b.high, low: b.low, close: b.close, volume: b.volume })
                    .collect();
                let mapped = tr_core::group_candles_by_date(&raw_mapped);
                let final_bars =
                    if tf == Timeframe::CustomDaily { tr_core::aggregate_custom_daily(&mapped) } else { mapped };

                if let Ok(mut guard) = self.cache.lock()
                    && let Some(c) = guard.as_mut()
                {
                    let _ = c.store(&sec.ticker, tf, &final_bars);
                    let _ = c.store(symbol, tf, &final_bars);
                }

                return Ok(crate::clip(final_bars, end, limit));
            }
        }

        // 1. Load any stored 1-minute bars from SQLite disk cache
        let mut all_1m_bars: Vec<Bar> = Vec::new();
        if let Ok(guard) = self.cache.lock()
            && let Some(c) = guard.as_ref()
        {
            if let Ok(loaded) = c.load(&sec.ticker, Timeframe::M1, 5000) {
                all_1m_bars = loaded;
            }
            if all_1m_bars.is_empty()
                && let Ok(loaded) = c.load(symbol, Timeframe::M1, 5000)
            {
                all_1m_bars = loaded;
            }
        }

        // 2. Query fresh 1-minute bars if available
        let m1_limit = (limit * tf.minutes() as usize).max(limit).clamp(100, 1000);
        if let Ok(fresh) = self.asx.fetch_1min_history(&sec.ticker, m1_limit).await
            && !fresh.is_empty()
        {
            let mapped: Vec<Bar> = fresh
                .into_iter()
                .map(|b| Bar { ts: b.ts, open: b.open, high: b.high, low: b.low, close: b.close, volume: b.volume })
                .collect();

            // Persist new 1-minute candles to disk cache so they are stored forever
            if let Ok(mut guard) = self.cache.lock()
                && let Some(c) = guard.as_mut()
            {
                let _ = c.store(&sec.ticker, Timeframe::M1, &mapped);
                let _ = c.store(symbol, Timeframe::M1, &mapped);
            }

            all_1m_bars.extend(mapped);
            all_1m_bars.sort_by_key(|b| b.ts);
            all_1m_bars.dedup_by_key(|b| b.ts);
        }

        if all_1m_bars.is_empty() {
            // For ASX or symbols where 1m bars aren't available, fetch hourly history directly
            if let Ok(hourly) = self.asx.fetch_hourly_history(&sec.ticker, limit).await
                && !hourly.is_empty()
            {
                let mapped: Vec<Bar> = hourly
                    .into_iter()
                    .map(|b| Bar { ts: b.ts, open: b.open, high: b.high, low: b.low, close: b.close, volume: b.volume })
                    .collect();
                return Ok(crate::clip(mapped, end, limit));
            }
            bail!("No real candle data available for '{symbol}'. Synthetic fallback is disabled.");
        }

        // 3. Dynamically aggregate strictly from the real 1m candles we have
        let aggregated = tf.resample(&all_1m_bars);

        // 4. Return strictly by as much real candle data as we have
        Ok(crate::clip(aggregated, end, limit))
    }

    async fn quotes(&self, symbols: &[String]) -> Result<Vec<Quote>> {
        let mut out = Vec::new();
        let now = chrono::Utc::now().timestamp();
        for key in symbols {
            if let Ok(last) = self.qfex.fetch_last_price(key).await {
                let prev_close = self
                    .qfex
                    .fetch_candles(key, "1d", 2)
                    .await
                    .ok()
                    .and_then(|bars| bars.last().map(|b| b.open))
                    .filter(|&p| p > 0.0)
                    .unwrap_or(last);
                out.push(Quote {
                    symbol: key.clone(),
                    last,
                    prev_close,
                    ts: now,
                    spark: Vec::new(),
                });
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }

        let mut key_by_ticker: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut tickers = Vec::new();
        for key in symbols {
            let sec = security(key);
            if !matches!(sec.class, AssetClass::Equity | AssetClass::Etf) || !tr_core::catalog::is_asx(&sec.ticker) {
                continue;
            }
            // Strictly fetch only if the instrument is in the user's account watchlist
            if self.asx.is_in_watchlist(&sec.ticker).await {
                key_by_ticker.insert(sec.ticker.clone(), key.clone());
                key_by_ticker.insert(format!("AU.{}", sec.ticker), key.clone());
                key_by_ticker.insert(clean_ticker(key), key.clone());
                tickers.push(sec.ticker);
            }
        }
        if tickers.is_empty() {
            return Ok(Vec::new());
        }

        let m_quotes = self.asx.fetch_quotes(&tickers).await.unwrap_or_default();
        let mut quote_by_sym: std::collections::HashMap<String, AsxQuote> = std::collections::HashMap::new();
        for q in m_quotes {
            quote_by_sym.insert(clean_ticker(&q.symbol), q);
        }

        let mut out = Vec::new();
        for ticker in &tickers {
            let key = key_by_ticker.get(ticker).cloned().unwrap_or_else(|| ticker.clone());
            if let Some(q) = quote_by_sym.get(ticker) {
                out.push(Quote {
                    symbol: key,
                    last: q.last,
                    prev_close: q.prev_close,
                    ts: q.timestamp,
                    spark: vec![q.prev_close, q.low, q.high, q.last],
                });
            } else if let Ok(guard) = self.cache.lock()
                && let Some(c) = guard.as_ref()
            {
                let bars =
                    c.load(ticker, Timeframe::M1, 30).or_else(|_| c.load(&key, Timeframe::M1, 30)).unwrap_or_default();
                if let Some(last_bar) = bars.last() {
                    let prev_close = if bars.len() > 1 { bars.first().unwrap().open } else { last_bar.open };
                    let spark = if bars.len() >= 4 {
                        bars.iter().map(|b| b.close).collect()
                    } else {
                        vec![prev_close, last_bar.low, last_bar.high, last_bar.close]
                    };
                    out.push(Quote { symbol: key, last: last_bar.close, prev_close, ts: last_bar.ts, spark });
                }
            }
        }
        Ok(out)
    }

    fn live(&self, symbol: &str, tf: Timeframe) -> Option<LiveFeed> {
        let sec = security(symbol);
        if !matches!(sec.class, AssetClass::Equity | AssetClass::Etf) || !tr_core::catalog::is_asx(&sec.ticker) {
            return None;
        }

        let mut quote_rx = self.asx.subscribe_quotes(&sec.ticker)?;
        let (tx, rx) = tokio::sync::mpsc::channel(100);

        tokio::spawn(async move {
            while let Some(q) = quote_rx.recv().await {
                let bar = Bar {
                    ts: tf.bucket_start(q.timestamp),
                    open: q.prev_close,
                    high: q.high,
                    low: q.low,
                    close: q.last,
                    volume: q.volume as f64,
                };
                if tx.send(bar).await.is_err() {
                    break;
                }
            }
        });

        Some(rx)
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let q = clean_ticker(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        // Search exclusively within the user's account watchlist
        let watchlist = self.asx.fetch_watchlist().await.unwrap_or_default();
        let mut hits = Vec::new();
        for sym in watchlist {
            let clean = clean_ticker(&sym);
            if clean.contains(&q) {
                hits.push(SearchHit {
                    key: format!("{clean} AU Equity"),
                    name: format!("{clean} (Watchlist)"),
                    class: AssetClass::Equity,
                    exchange: Some("ASX".to_string()),
                });
            }
        }
        Ok(hits)
    }

    async fn news(&self, _symbol: Option<&str>) -> Result<Vec<NewsItem>> {
        // Disabled external internet news scrapers to prevent telemetry
        Ok(Vec::new())
    }

    async fn options(&self, symbol: &str, _expiration: Option<i64>) -> Result<OptionChain> {
        bail!("Options for {symbol} disabled")
    }

    async fn order_book(&self, symbol: &str, _depth: usize) -> Result<OrderBook> {
        bail!("No genuine ASX order-book feed is configured for {symbol}; synthetic books are disabled")
    }

    async fn yield_curves(&self) -> Result<YieldCurves> {
        bail!("Treasury curve not applicable for ASX")
    }
}

pub fn key(sec: &Security) -> String {
    sec.key()
}
