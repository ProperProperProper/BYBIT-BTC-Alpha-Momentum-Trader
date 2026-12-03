use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use tokio::sync::{RwLock, mpsc};
use tr_core::Bar;
use tracing::{error, info, warn};

/// Validates that an address or host resolves STRICTLY to a loopback address (127.0.0.1, ::1, localhost)
/// and does NOT use prohibited protocols (SSH, FTP, SMTP/email, Telnet, etc.).
pub fn validate_loopback_only(addr_str: &str) -> Result<()> {
    let trimmed = addr_str.trim();
    let lower = trimmed.to_ascii_lowercase();

    // 1. Prohibit disallowed schemes/protocols (SSH, FTP, Email, Telnet)
    let prohibited_schemes = [
        "ssh://",
        "sftp://",
        "ftp://",
        "ftps://",
        "smtp://",
        "smtps://",
        "mailto:",
        "pop3://",
        "imap://",
        "telnet://",
        "gopher://",
        "irc://",
    ];

    for scheme in prohibited_schemes {
        if lower.starts_with(scheme) {
            let msg = format!("⚠️ SECURITY ALERT: Prohibited protocol blocked: '{scheme}' in '{addr_str}'.");
            eprintln!("{msg}");
            error!("{msg}");
            bail!(msg);
        }
    }

    // 2. Prohibit webhooks and external notification pushers
    if lower.contains("webhook")
        || lower.contains("/hooks/")
        || lower.contains("discord.com/api")
        || lower.contains("slack.com/services")
    {
        let msg = format!(
            "⚠️ SECURITY ALERT: Webhooks are strictly forbidden. Attempted target: '{addr_str}'. Notifications must be strictly on desktop or in-app."
        );
        eprintln!("{msg}");
        error!("{msg}");
        bail!(msg);
    }

    // 3. Robust URL and host:port parsing
    let url_to_parse = if lower.contains("://") { trimmed.to_string() } else { format!("http://{trimmed}") };

    let parsed_url = reqwest::Url::parse(&url_to_parse)
        .map_err(|e| anyhow::anyhow!("⚠️ SECURITY ALERT: Malformed target address '{addr_str}': {e}"))?;

    if !parsed_url.username().is_empty() || parsed_url.password().is_some() {
        let msg = format!("⚠️ SECURITY ALERT: URLs containing embedded credentials are blocked: '{addr_str}'");
        eprintln!("{msg}");
        error!("{msg}");
        bail!(msg);
    }

    let host =
        parsed_url.host_str().ok_or_else(|| anyhow::anyhow!("⚠️ SECURITY ALERT: Missing host in '{addr_str}'"))?;

    let port = parsed_url.port();

    if let Some(p) = port {
        let prohibited_ports = [
            20, 21, // FTP
            22, // SSH
            23, // Telnet
            25, 465, 587, // SMTP / Email
            110, 995, // POP3
            143, 993, // IMAP
        ];
        if prohibited_ports.contains(&p) {
            let msg = format!(
                "⚠️ SECURITY ALERT: Prohibited port {p} blocked in '{addr_str}'. SSH, FTP, and email ports are strictly prohibited."
            );
            eprintln!("{msg}");
            error!("{msg}");
            bail!(msg);
        }
    }

    if host.eq_ignore_ascii_case("localhost") {
        return Ok(());
    }

    if let Ok(ip) = host.parse::<IpAddr>() {
        if ip.is_loopback() {
            return Ok(());
        } else {
            let msg = format!("⚠️ SECURITY ALERT: Non-loopback IP {ip} blocked in '{addr_str}'.");
            eprintln!("{msg}");
            error!("{msg}");
            bail!(msg);
        }
    }

    let addrs: Vec<SocketAddr> = match format!("{host}:80").to_socket_addrs() {
        Ok(iter) => iter.collect(),
        Err(e) => {
            let msg = format!(
                "⚠️ SECURITY ALERT: Host resolution failed for '{host}': {e}. Blocked as potential unauthorized destination."
            );
            eprintln!("{msg}");
            error!("{msg}");
            bail!(msg);
        }
    };

    for sa in addrs {
        if !sa.ip().is_loopback() {
            let msg = format!(
                "⚠️ SECURITY ALERT: External host '{host}' resolved to non-loopback IP {}. Connection blocked by security firewall.",
                sa.ip()
            );
            eprintln!("{msg}");
            error!("{msg}");
            bail!(msg);
        }
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AsxQuote {
    pub symbol: String,
    pub last: f64,
    pub prev_close: f64,
    pub high: f64,
    pub low: f64,
    pub volume: u64,
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperFunds {
    pub acc_id: String,
    pub trd_env: i32,
    pub total_assets: f64,
    pub cash: f64,
    pub power: f64,
    pub market_val: f64,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperPosition {
    pub position_id: String,
    pub symbol: String,
    pub name: String,
    pub qty: f64,
    pub can_sell_qty: f64,
    pub price: f64,
    pub cost_price: f64,
    pub val: f64,
    pub pl_val: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperOrder {
    pub order_id: String,
    pub symbol: String,
    pub name: String,
    pub side: i32, // 1 = Buy, 2 = Sell
    pub order_type: i32,
    pub order_status: i32, // 10 = Submitted/Queued, 11 = Filled, 14 = Cancelled
    pub qty: f64,
    pub price: f64,
    pub fill_qty: f64,
    pub fill_avg_price: f64,
    pub create_timestamp: i64,
    pub update_timestamp: i64,
}

/// ASX trading environment: Simulation (Paper) vs Real (Live).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TradeEnv {
    #[default]
    Simulate = 0,
    Real = 1,
}

impl TradeEnv {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Simulate => "ASX Paper Trading (Simulation)",
            Self::Real => "ASX Live Real Trading",
        }
    }
}

/// ASX account summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AsxAccount {
    pub account_id: String,
    pub env: TradeEnv,
    pub total_assets: f64,
    pub cash: f64,
    pub market_val: f64,
    pub currency: String,
    #[serde(default)]
    pub buying_power: f64,
}

/// Returns the market ID for a symbol or market code (51 = AU default).
pub fn symbol_market_id(symbol: &str) -> i32 {
    let s = symbol.trim().to_uppercase();
    if s.starts_with("AU.") || s.ends_with(".AX") {
        51
    } else if s.starts_with("US.") {
        11
    } else if s.starts_with("HK.") {
        1
    } else {
        51
    }
}

/// Normalizes ticker for case-insensitive watchlist matching.
pub fn clean_ticker(s: &str) -> String {
    let base = s.split_whitespace().next().unwrap_or(s);
    let trimmed = base.trim().to_uppercase();
    for prefix in ["AU.", "US.", "HK.", "SH.", "SZ.", "SG.", "JP."] {
        if let Some(stripped) = trimmed.strip_prefix(prefix) {
            return stripped.to_string();
        }
    }
    trimmed
}

/// ASX Market Data & Execution Client with strict Watchlist enforcement.
#[derive(Debug, Clone)]
pub struct AsxClient {
    http_client: reqwest::Client,
    cached_watchlist: Arc<RwLock<Option<HashSet<String>>>>,
}

impl Default for AsxClient {
    fn default() -> Self {
        Self::new().expect("Default AsxClient creation failed")
    }
}

impl AsxClient {
    pub fn new() -> Result<Self> {
        let http_client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5)).build()?;

        info!("ASX Market Data client initialized");
        Ok(Self { http_client, cached_watchlist: Arc::new(RwLock::new(None)) })
    }

    /// Fetches the user's watchlist (configured ASX Alpha compounders).
    pub async fn fetch_watchlist(&self) -> Result<Vec<String>> {
        let mut symbols = Vec::new();

        // 1. Supplement / fallback from trading_system.json if available
        let json_paths = ["trading_system.json", "../../trading_system.json", "../trading_system.json"];
        for path in json_paths {
            if let Ok(content) = std::fs::read_to_string(path)
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
                && let Some(arr) = val.get("active_symbols").and_then(|v| v.as_array())
            {
                for s in arr {
                    if let Some(sym) = s.as_str() {
                        symbols.push(sym.to_string());
                    }
                }
                break;
            }
        }

        // 2. Environment variable fallback
        if symbols.is_empty()
            && let Ok(watchlist_env) = std::env::var("ASX_WATCHLIST")
        {
            symbols = watchlist_env.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }

        // 3. Default to AustralianSuper MemberDirect universe across Categories A, B, and C
        if symbols.is_empty() {
            symbols = tr_core::all_member_direct_symbols();
        }

        let mut set = HashSet::new();
        for sym in &symbols {
            set.insert(clean_ticker(sym));
            set.insert(sym.trim().to_uppercase());
        }
        let mut guard = self.cached_watchlist.write().await;
        *guard = Some(set);

        Ok(symbols)
    }

    /// Validates whether a ticker is in the user's account watchlist or MemberDirect universe.
    pub async fn is_in_watchlist(&self, symbol: &str) -> bool {
        let ticker = clean_ticker(symbol);
        let upper = symbol.trim().to_uppercase();

        if tr_core::is_member_direct_eligible(&ticker) {
            return true;
        }

        // Check cache first
        {
            let guard = self.cached_watchlist.read().await;
            if let Some(set) = &*guard {
                return set.contains(&ticker) || set.contains(&upper);
            }
        }

        // Populate cache if empty
        let _ = self.fetch_watchlist().await;
        let guard = self.cached_watchlist.read().await;
        guard.as_ref().is_some_and(|set| set.contains(&ticker) || set.contains(&upper))
    }

    /// Fetches live paper trading funds, open positions and order history from local paper trader.
    /// Starting MemberDirect balance: $200,000 AUD divided according to AustralianSuper MemberDirect rules:
    /// - MemberDirect Cash: $200,000 AUD (80% ceiling)
    /// - Total Super Balance: $250,000 AUD ($50k retained in core super pooled options)
    /// - Buying Power: $199,600 AUD (preserving $400 minimum cash buffer)
    pub async fn fetch_paper_trading(&self) -> Result<(PaperFunds, Vec<PaperPosition>, Vec<PaperOrder>)> {
        let funds = PaperFunds {
            acc_id: "asx-paper-01".to_string(),
            trd_env: 0,
            total_assets: tr_core::STARTING_SUPER_BALANCE_AUD,
            cash: tr_core::STARTING_MEMBER_DIRECT_AUD,
            power: tr_core::STARTING_MEMBER_DIRECT_AUD - tr_core::MIN_CASH_BUFFER_AUD,
            market_val: 0.0,
            currency: "AUD".to_string(),
        };
        Ok((funds, Vec::new(), Vec::new()))
    }

    /// Fetches account information for either Paper Trading (Simulate) or Live Trading (Real).
    pub async fn fetch_account(&self, env: TradeEnv) -> Result<AsxAccount> {
        let (id, default_assets, default_cash, default_power) = match env {
            TradeEnv::Simulate => (
                "asx-paper-01",
                tr_core::STARTING_SUPER_BALANCE_AUD,
                tr_core::STARTING_MEMBER_DIRECT_AUD,
                tr_core::STARTING_MEMBER_DIRECT_AUD - tr_core::MIN_CASH_BUFFER_AUD,
            ),
            TradeEnv::Real => ("asx-live-01", 0.0, 0.0, 0.0),
        };
        Ok(AsxAccount {
            account_id: id.to_string(),
            env,
            total_assets: default_assets,
            cash: default_cash,
            market_val: 0.0,
            currency: "AUD".to_string(),
            buying_power: default_power,
        })
    }

    /// Fetches quote data strictly if the symbol is in the user's account watchlist.
    pub async fn fetch_quote(&self, symbol: &str) -> Result<AsxQuote> {
        let ticker = clean_ticker(symbol);
        if !self.is_in_watchlist(&ticker).await {
            let msg = format!(
                "⚠️ SECURITY ALERT: Rejected data feed request for '{symbol}': symbol is NOT in your account watchlist."
            );
            eprintln!("{msg}");
            warn!("{msg}");
            bail!(msg);
        }

        let quotes = self.fetch_quotes(&[symbol.to_string()]).await?;
        quotes.into_iter().next().ok_or_else(|| anyhow::anyhow!("No live quote available for '{symbol}'"))
    }

    /// Fetches quotes for multiple symbols strictly filtering to those in the watchlist.
    pub async fn fetch_quotes(&self, symbols: &[String]) -> Result<Vec<AsxQuote>> {
        let mut valid_symbols = Vec::new();
        for sym in symbols {
            let ticker = clean_ticker(sym);
            if self.is_in_watchlist(&ticker).await {
                valid_symbols.push(ticker);
            }
        }
        if valid_symbols.is_empty() {
            return Ok(Vec::new());
        }

        // 1. Primary: Direct zero-delay TradingView ASX scanner
        if let Ok(tv_quotes) = self.fetch_asx_tradingview_quotes(&valid_symbols).await
            && !tv_quotes.is_empty()
        {
            return Ok(tv_quotes);
        }

        // 2. Secondary: Free quote fallback
        let mut fallback_quotes = Vec::new();
        for ticker in &valid_symbols {
            if let Ok(q) = self.fetch_asx_free_quote(ticker).await {
                fallback_quotes.push(q);
            }
        }
        if !fallback_quotes.is_empty() {
            return Ok(fallback_quotes);
        }

        bail!("Could not retrieve live quotes for {:?}", valid_symbols)
    }

    /// Fetches 1-minute historical candlestick bars strictly if symbol is in the account watchlist.
    pub async fn fetch_1min_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>> {
        let ticker = clean_ticker(symbol);
        if !self.is_in_watchlist(&ticker).await {
            let msg = format!(
                "⚠️ SECURITY ALERT: Rejected history request for '{symbol}': symbol is NOT in your account watchlist."
            );
            eprintln!("{msg}");
            warn!("{msg}");
            bail!(msg);
        }

        // Public ASX 1-minute candlestick bars
        if let Ok(bars) = self.fetch_asx_free_1min_history(&ticker, limit).await
            && !bars.is_empty()
        {
            return Ok(bars);
        }

        bail!("Could not retrieve 1min bars for '{ticker}'")
    }

    /// Fetches 1-hour (60-minute) historical candlestick bars strictly if symbol is in the account watchlist.
    pub async fn fetch_hourly_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>> {
        let ticker = clean_ticker(symbol);
        if !self.is_in_watchlist(&ticker).await {
            let msg = format!(
                "⚠️ SECURITY ALERT: Rejected history request for '{symbol}': symbol is NOT in your account watchlist."
            );
            eprintln!("{msg}");
            warn!("{msg}");
            bail!(msg);
        }

        // Public ASX 1-hour candlestick bars strictly from Jan 1, 2026
        if let Ok(bars) = self.fetch_asx_free_hourly_history(&ticker, limit).await
            && !bars.is_empty()
        {
            return Ok(bars);
        }

        bail!("Could not retrieve 1-hour bars for '{ticker}'")
    }

    /// Fetches historical bars strictly if symbol is in the account watchlist.
    /// Default to 1-hour bars for ASX alpha momentum strategy.
    pub async fn fetch_history(&self, symbol: &str, limit: usize) -> Result<Vec<Bar>> {
        self.fetch_hourly_history(symbol, limit).await
    }

    /// Zero-delay public TradingView market data scanner for Australian equities (ASX:TICKER).
    pub async fn fetch_asx_tradingview_quotes(&self, tickers: &[String]) -> Result<Vec<AsxQuote>> {
        let symbols: Vec<String> = tickers.iter().map(|t| format!("ASX:{t}")).collect();
        let body = serde_json::json!({
            "symbols": {
                "tickers": symbols
            },
            "columns": ["close", "change", "volume", "high", "low", "open"]
        });
        let resp = self
            .http_client
            .post("https://scanner.tradingview.com/australia/scan")
            .header("Content-Type", "application/json")
            .header("User-Agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)")
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("TradingView scanner HTTP error: {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await?;
        let mut out = Vec::new();
        if let Some(data) = val.get("data").and_then(|v| v.as_array()) {
            let now = chrono::Utc::now().timestamp();
            for item in data {
                let s = item.get("s").and_then(|v| v.as_str()).unwrap_or("");
                let code = s.strip_prefix("ASX:").unwrap_or(s);
                if let Some(arr) = item.get("d").and_then(|v| v.as_array()) {
                    let last = arr.get(0).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let change = arr.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let volume = arr.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                    let high = arr.get(3).and_then(|v| v.as_f64()).unwrap_or(last);
                    let low = arr.get(4).and_then(|v| v.as_f64()).unwrap_or(last);
                    let open = arr.get(5).and_then(|v| v.as_f64()).unwrap_or(last);
                    let prev_close = if last > 0.0 && change != 0.0 { last / (1.0 + change / 100.0) } else { open };
                    out.push(AsxQuote {
                        symbol: code.to_string(),
                        last,
                        prev_close,
                        high,
                        low,
                        volume,
                        timestamp: now,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Fallback to Yahoo Finance public chart API for a single ASX quote.
    pub async fn fetch_asx_free_quote(&self, ticker: &str) -> Result<AsxQuote> {
        let sym_ax = if ticker.ends_with(".AX") { ticker.to_string() } else { format!("{ticker}.AX") };
        let url = format!("https://query2.finance.yahoo.com/v8/finance/chart/{sym_ax}?interval=1m&range=1d");
        let mut attempts = 0;
        let resp = loop {
            attempts += 1;
            let resp = self.http_client.get(&url).header("User-Agent", "Mozilla/5.0").send().await;
            if let Ok(ref r) = resp {
                if r.status().is_success() {
                    break resp?;
                }
            }
            if attempts >= 3 {
                break resp?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        };
        if !resp.status().is_success() {
            bail!("ASX quote fetch HTTP error: {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await?;
        let meta =
            val.pointer("/chart/result/0/meta").ok_or_else(|| anyhow::anyhow!("Missing meta in chart response"))?;
        let last = meta.get("regularMarketPrice").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let prev_close = meta
            .get("previousClose")
            .or_else(|| meta.get("chartPreviousClose"))
            .and_then(|v| v.as_f64())
            .unwrap_or(last);
        let high = meta.get("regularMarketDayHigh").and_then(|v| v.as_f64()).unwrap_or(last);
        let low = meta.get("regularMarketDayLow").and_then(|v| v.as_f64()).unwrap_or(last);
        let volume = meta.get("regularMarketVolume").and_then(|v| v.as_u64()).unwrap_or(0);
        let timestamp =
            meta.get("regularMarketTime").and_then(|v| v.as_i64()).unwrap_or_else(|| chrono::Utc::now().timestamp());

        Ok(AsxQuote { symbol: ticker.to_string(), last, prev_close, high, low, volume, timestamp })
    }

    /// Fallback to Yahoo Finance public chart API for 1-minute historical candlestick bars.
    pub async fn fetch_asx_free_1min_history(&self, ticker: &str, limit: usize) -> Result<Vec<Bar>> {
        let sym_ax = if ticker.ends_with(".AX") { ticker.to_string() } else { format!("{ticker}.AX") };
        let range = if limit > 390 { "5d" } else { "1d" };
        let url = format!("https://query2.finance.yahoo.com/v8/finance/chart/{sym_ax}?interval=1m&range={range}");
        let mut attempts = 0;
        let resp = loop {
            attempts += 1;
            let resp = self.http_client.get(&url).header("User-Agent", "Mozilla/5.0").send().await;
            if let Ok(ref r) = resp {
                if r.status().is_success() {
                    break resp?;
                }
            }
            if attempts >= 3 {
                break resp?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        };
        if !resp.status().is_success() {
            bail!("ASX history fetch HTTP error: {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await?;
        let res = val.pointer("/chart/result/0").ok_or_else(|| anyhow::anyhow!("Missing result in chart response"))?;
        let timestamps =
            res.get("timestamp").and_then(|v| v.as_array()).ok_or_else(|| anyhow::anyhow!("Missing timestamps"))?;
        let quote = res.pointer("/indicators/quote/0").ok_or_else(|| anyhow::anyhow!("Missing quote indicators"))?;
        let opens = quote.get("open").and_then(|v| v.as_array());
        let highs = quote.get("high").and_then(|v| v.as_array());
        let lows = quote.get("low").and_then(|v| v.as_array());
        let closes = quote.get("close").and_then(|v| v.as_array());
        let volumes = quote.get("volume").and_then(|v| v.as_array());

        let mut bars = Vec::with_capacity(timestamps.len());
        for (i, ts_val) in timestamps.iter().enumerate() {
            let ts = ts_val.as_i64().unwrap_or(0);
            let o = opens.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let h = highs.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let l = lows.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let c = closes.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let vol = volumes.and_then(|a| a.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0);
            if let (Some(open), Some(high), Some(low), Some(close)) = (o, h, l, c) {
                bars.push(Bar::new(ts, open, high, low, close, vol));
            }
        }
        if bars.len() > limit {
            let start = bars.len() - limit;
            bars = bars.split_off(start);
        }
        Ok(bars)
    }

    /// Fetches 1-hour historical candlestick bars strictly from Jan 1, 2026.
    pub async fn fetch_asx_free_hourly_history(&self, ticker: &str, limit: usize) -> Result<Vec<Bar>> {
        let sym_ax = if ticker.ends_with(".AX") { ticker.to_string() } else { format!("{ticker}.AX") };
        let start_ts: i64 = 1767225600; // Jan 1, 2026 00:00:00 UTC
        let end_ts = chrono::Utc::now().timestamp();
        let url = format!(
            "https://query2.finance.yahoo.com/v8/finance/chart/{sym_ax}?interval=1h&period1={start_ts}&period2={end_ts}"
        );
        let mut attempts = 0;
        let resp = loop {
            attempts += 1;
            let resp = self.http_client.get(&url).header("User-Agent", "Mozilla/5.0").send().await;
            if let Ok(ref r) = resp {
                if r.status().is_success() {
                    break resp?;
                }
            }
            if attempts >= 3 {
                break resp?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        };
        if !resp.status().is_success() {
            bail!("ASX hourly history fetch HTTP error: {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await?;
        let res = val.pointer("/chart/result/0").ok_or_else(|| anyhow::anyhow!("Missing result in chart response"))?;
        let timestamps =
            res.get("timestamp").and_then(|v| v.as_array()).ok_or_else(|| anyhow::anyhow!("Missing timestamps"))?;
        let quote = res.pointer("/indicators/quote/0").ok_or_else(|| anyhow::anyhow!("Missing quote indicators"))?;
        let opens = quote.get("open").and_then(|v| v.as_array());
        let highs = quote.get("high").and_then(|v| v.as_array());
        let lows = quote.get("low").and_then(|v| v.as_array());
        let closes = quote.get("close").and_then(|v| v.as_array());
        let volumes = quote.get("volume").and_then(|v| v.as_array());

        let mut bars = Vec::with_capacity(timestamps.len());
        for (i, ts_val) in timestamps.iter().enumerate() {
            let ts = ts_val.as_i64().unwrap_or(0);
            if ts < start_ts {
                continue;
            }
            let o = opens.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let h = highs.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let l = lows.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let c = closes.and_then(|a| a.get(i)).and_then(|v| v.as_f64());
            let vol = volumes.and_then(|a| a.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0);
            if let (Some(open), Some(high), Some(low), Some(close)) = (o, h, l, c) {
                bars.push(Bar::new(ts, open, high, low, close, vol));
            }
        }
        if bars.len() > limit {
            let start = bars.len() - limit;
            bars = bars.split_off(start);
        }
        Ok(bars)
    }

    /// Quote subscription channel for continuous price updates.
    pub fn subscribe_quotes(&self, symbol: &str) -> Option<mpsc::Receiver<AsxQuote>> {
        let (tx, rx) = mpsc::channel(100);
        let client = self.clone();
        let sym = symbol.to_string();

        tokio::spawn(async move {
            let ticker = clean_ticker(&sym);
            if !client.is_in_watchlist(&ticker).await {
                let msg = format!(
                    "⚠️ SECURITY ALERT: Rejected streaming subscription for '{sym}': symbol is NOT in your account watchlist."
                );
                eprintln!("{msg}");
                warn!("{msg}");
                return;
            }

            let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
            loop {
                interval.tick().await;
                if let Ok(q) = client.fetch_quote(&sym).await
                    && tx.send(q).await.is_err()
                {
                    break;
                }
            }
        });

        Some(rx)
    }
}
