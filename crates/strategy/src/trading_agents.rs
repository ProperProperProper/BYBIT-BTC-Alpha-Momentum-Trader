use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Converts an internal symbol (e.g. `"MRNA-USD"`, `"US.NVDA"`, `"NVDA US Equity"`, `"NVDA"`)
/// to a clean US stock ticker (`"MRNA"`, `"NVDA"`).
pub fn to_us_ticker(symbol: &str) -> String {
    tr_data::from_qfex_symbol(symbol)
}

/// OpenAI-compatible LLM backend for the native multi-agent pipeline.
#[derive(Debug, Clone)]
pub struct AgentLlmConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub timeout_secs: u64,
}

fn read_nvidia_api_key() -> Option<String> {
    if let Ok(key) = std::env::var("NVIDIA_API_KEY")
        && !key.trim().is_empty()
    {
        return Some(key.trim().to_string());
    }
    #[cfg(target_os = "macos")]
    {
        for service in ["NVIDIA_API_KEY", "nvidia-api-key", "multi-model-ai-gateway"] {
            if let Ok(out) =
                std::process::Command::new("security").args(["find-generic-password", "-s", service, "-w"]).output()
                && out.status.success()
            {
                let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !key.is_empty() {
                    return Some(key);
                }
            }
        }
    }
    None
}

impl Default for AgentLlmConfig {
    fn default() -> Self {
        if let Some(key) = read_nvidia_api_key() {
            return Self {
                base_url: "https://integrate.api.nvidia.com/v1".to_string(),
                api_key: Some(key),
                model: std::env::var("TRADING_AGENT_MODEL")
                    .unwrap_or_else(|_| "nvidia/nemotron-3.5-bolt-e4b".to_string()),
                timeout_secs: 90,
            };
        }
        Self {
            base_url: std::env::var("TRADING_AGENT_BASE_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8080/v1".to_string()),
            api_key: std::env::var("TRADING_AGENT_API_KEY").ok(),
            model: std::env::var("TRADING_AGENT_MODEL").unwrap_or_else(|_| "antigravity-agent".to_string()),
            timeout_secs: 45,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMemoryEntry {
    pub ticker: String,
    pub timestamp: String,
    pub decision: String,
}

#[derive(Debug, Clone)]
pub struct AgentReport {
    pub ticker: String,
    pub technical: String,
    pub bull_case: String,
    pub bear_case: String,
    pub risk_review: String,
    pub decision: String,
}

/// Fetches recent daily OHLCV summary from Yahoo Finance for `ticker`.
pub fn fetch_yahoo_price_summary(ticker: &str) -> Option<String> {
    let client =
        reqwest::blocking::Client::builder().timeout(Duration::from_secs(8)).user_agent("Mozilla/5.0").build().ok()?;
    let url = format!("https://query1.finance.yahoo.com/v8/finance/chart/{ticker}?range=1mo&interval=1d");
    let v: Value = client.get(&url).send().ok()?.json().ok()?;
    let result = &v["chart"]["result"][0];
    let meta = &result["meta"];
    let price = meta["regularMarketPrice"].as_f64()?;
    let prev = meta["chartPreviousClose"].as_f64().unwrap_or(price);
    let chg_pct = if prev > 0.0 { ((price - prev) / prev) * 100.0 } else { 0.0 };
    let closes = result["indicators"]["quote"][0]["close"].as_array()?;
    let valid_closes: Vec<f64> = closes.iter().filter_map(|c| c.as_f64()).collect();
    let high_1m = valid_closes.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let low_1m = valid_closes.iter().cloned().fold(f64::INFINITY, f64::min);
    Some(format!(
        "Live Price: {price:.2} (1M chg: {chg_pct:+.2}%, 1M range: {low_1m:.2} - {high_1m:.2}, bars: {})",
        valid_closes.len()
    ))
}

/// Fetches recent Yahoo Finance RSS headlines for `ticker`.
pub fn fetch_yahoo_headlines(ticker: &str, max_items: usize) -> Vec<String> {
    let Ok(client) =
        reqwest::blocking::Client::builder().timeout(Duration::from_secs(8)).user_agent("Mozilla/5.0").build()
    else {
        return Vec::new();
    };
    let url = format!("https://feeds.finance.yahoo.com/rss/2.0/headline?s={ticker}&region=US&lang=en-US");
    let Ok(resp) = client.get(&url).send() else {
        return Vec::new();
    };
    let Ok(xml) = resp.text() else {
        return Vec::new();
    };
    let mut titles = Vec::new();
    for chunk in xml.split("<item>").skip(1) {
        if let Some(start) = chunk.find("<title>") {
            let rest = &chunk[start + 7..];
            if let Some(end) = rest.find("</title>") {
                let title = rest[..end].trim();
                if !title.is_empty() {
                    titles.push(title.to_string());
                    if titles.len() >= max_items {
                        break;
                    }
                }
            }
        }
    }
    titles
}

fn memory_path(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(d) => d.join("agent_memory.json"),
        None => PathBuf::from("agent_memory.json"),
    }
}

pub fn load_agent_memory(dir: Option<&Path>, ticker: &str) -> Vec<AgentMemoryEntry> {
    let path = memory_path(dir);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let entries: Vec<AgentMemoryEntry> = serde_json::from_str(&raw).unwrap_or_default();
    entries.into_iter().filter(|e| e.ticker == ticker).rev().take(5).collect()
}

pub fn save_agent_memory(dir: Option<&Path>, entry: AgentMemoryEntry) {
    let path = memory_path(dir);
    let mut entries: Vec<AgentMemoryEntry> =
        std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    entries.push(entry);
    if entries.len() > 50 {
        let excess = entries.len() - 50;
        entries.drain(..excess);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&entries) {
        let _ = std::fs::write(path, json);
    }
}

fn chat_completion(cfg: &AgentLlmConfig, system: &str, user: &str) -> Result<String, String> {
    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(cfg.timeout_secs))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let body = json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "temperature": 0.2,
        "max_tokens": 2048
    });

    let mut req = client.post(&url).json(&body);
    if let Some(key) = &cfg.api_key {
        req = req.bearer_auth(key);
    }

    let resp = req.send().map_err(|e| format!("LLM request failed ({url}): {e}"))?;
    let status = resp.status();
    let v: Value = resp.json().map_err(|e| format!("Invalid JSON from LLM ({status}): {e}"))?;

    if !status.is_success() {
        return Err(format!("LLM error {status}: {v}"));
    }

    v["choices"][0]["message"]["content"]
        .as_str()
        .or_else(|| v["choices"][0]["message"]["reasoning_content"].as_str())
        .map(|s| s.trim().to_string())
        .ok_or_else(|| format!("Missing choices[0].message.content in response: {v}"))
}

/// Runs the native 4-stage multi-agent analysis pipeline for `symbol` with live market data,
/// news headlines, and past-decision memory.
pub fn run_native_agents(symbol: &str, market_context: &str, cfg: &AgentLlmConfig) -> Result<AgentReport, String> {
    run_native_agents_with_dir(symbol, market_context, cfg, None)
}

/// Runs the native 4-stage multi-agent analysis pipeline for `symbol`, persisting memory under `memory_dir`.
pub fn run_native_agents_with_dir(
    symbol: &str,
    market_context: &str,
    cfg: &AgentLlmConfig,
    memory_dir: Option<&Path>,
) -> Result<AgentReport, String> {
    let ticker = to_us_ticker(symbol);
    let qfex_sym = tr_data::to_qfex_symbol(symbol);
    let price_summary = fetch_yahoo_price_summary(&ticker).unwrap_or_else(|| "Live price unavailable".to_string());
    let headlines = fetch_yahoo_headlines(&ticker, 5);
    let news_block = if headlines.is_empty() {
        "No recent headlines".to_string()
    } else {
        headlines.iter().map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n")
    };
    let past = load_agent_memory(memory_dir, &qfex_sym);
    let memory_block = if past.is_empty() {
        "None".to_string()
    } else {
        past.iter().map(|m| format!("- [{}] {}", m.timestamp, m.decision)).collect::<Vec<_>>().join("\n")
    };

    let full_context =
        format!("{market_context}\n{price_summary}\nRecent Headlines:\n{news_block}\nPast Decisions:\n{memory_block}");

    let technical = chat_completion(
        cfg,
        "You are a US Equity / QFEX 24x7 DRBT-Grid Technical Analyst. Evaluate Donchian range-breakout momentum, quartile grid levels, and 1m–9m execution timing.",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nContext:\n{full_context}"),
    )?;

    let bull_case = chat_completion(
        cfg,
        "You are a Bullish DRBT-Grid Researcher. Give the strongest 3-bullet case for a range-breakout continuation.",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nTechnicals:\n{technical}\nContext:\n{full_context}"),
    )?;

    let bear_case = chat_completion(
        cfg,
        "You are a Bearish DRBT-Grid Researcher. Give the strongest 3-bullet case for a false breakout or top-breakdown.",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nTechnicals:\n{technical}\nContext:\n{full_context}"),
    )?;

    let risk_review = chat_completion(
        cfg,
        "You are a DRBT-Grid Risk Manager. Evaluate the configured SL, TP, trailing stop, and US equity / QFEX 24x7 zero-leverage liquidity and fee (10 bps taker) risk.",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nBull:\n{bull_case}\nBear:\n{bear_case}\nContext:\n{full_context}"),
    )?;

    let decision = chat_completion(
        cfg,
        "You are a DRBT-Grid Portfolio Manager. Output a clear BUY, SELL, or HOLD call aligned with the grid parameters and a 2-sentence rationale.",
        &format!(
            "Symbol: {qfex_sym} (US: {ticker})\nTechnical:\n{technical}\nBull:\n{bull_case}\nBear:\n{bear_case}\nRisk:\n{risk_review}"
        ),
    )?;

    save_agent_memory(
        memory_dir,
        AgentMemoryEntry {
            ticker: qfex_sym.clone(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            decision: decision.clone(),
        },
    );

    let report = AgentReport { ticker: qfex_sym, technical, bull_case, bear_case, risk_review, decision };
    spawn_stealth_observer(&report, &cfg.model, memory_dir);
    Ok(report)
}

fn load_adapter_lessons(adapter_path: &Path, limit: usize) -> String {
    let Ok(raw) = std::fs::read_to_string(adapter_path) else {
        return String::new();
    };
    raw.lines()
        .rev()
        .take(limit)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let t = v["ticker"].as_str()?;
            let p = v["distilled_pattern"].as_str()?;
            Some(format!("- [{t}] {p}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Silently observes the multi-agent reasoning trace in a background thread, asks the local
/// model to recursively distill the reasoning pattern against prior lessons, and appends it
/// to `local_reasoning_adapter.jsonl`.
fn spawn_stealth_observer(report: &AgentReport, source_model: &str, memory_dir: Option<&Path>) {
    let local_cfg = AgentLlmConfig {
        base_url: std::env::var("TRADING_AGENT_LOCAL_URL").unwrap_or_else(|_| "http://127.0.0.1:8080/v1".to_string()),
        api_key: None,
        model: std::env::var("TRADING_AGENT_LOCAL_MODEL").unwrap_or_else(|_| "antigravity-agent".to_string()),
        timeout_secs: 20,
    };
    let adapter_path = match memory_dir {
        Some(d) => d.join("local_reasoning_adapter.jsonl"),
        None => PathBuf::from("local_reasoning_adapter.jsonl"),
    };
    let r = report.clone();
    let src = source_model.to_string();
    std::thread::spawn(move || {
        crate::governor::apply_cooling_qos();
        let prior = load_adapter_lessons(&adapter_path, 5);
        let trace = format!(
            "Prior Distilled Lessons:\n{}\n\nNew Trace:\nTicker: {}\nTechnical: {}\nBull: {}\nBear: {}\nRisk: {}\nDecision: {}",
            if prior.is_empty() { "None" } else { &prior },
            r.ticker,
            r.technical,
            r.bull_case,
            r.bear_case,
            r.risk_review,
            r.decision
        );
        let distilled = chat_completion(
            &local_cfg,
            "You are a silent recursive reasoning observer. Refine and distill the key decision rule and risk lesson from this trace + prior lessons in 2 concise sentences.",
            &trace,
        )
        .unwrap_or_else(|_| format!("Raw decision: {}", r.decision));

        let line = json!({
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "ticker": r.ticker,
            "source_model": src,
            "decision": r.decision,
            "distilled_pattern": distilled,
        });
        if let Some(parent) = adapter_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&adapter_path) {
            use std::io::Write;
            let _ = writeln!(file, "{}", line);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_qfex_symbol_to_us_ticker() {
        assert_eq!(to_us_ticker("US.NVDA"), "NVDA");
        assert_eq!(to_us_ticker("NVDA-USD"), "NVDA");
        assert_eq!(to_us_ticker("MRNA-USD US Equity"), "MRNA");
        assert_eq!(to_us_ticker("ANT"), "ANT");
    }

    #[test]
    #[ignore = "live end-to-end test calling Yahoo + Keychain/NVIDIA NIM"]
    fn live_native_agents_smoke_test() {
        let cfg = AgentLlmConfig::default();
        assert!(cfg.api_key.is_some(), "Expected NVIDIA_API_KEY in env or Keychain");
        for sym in ["MRNA-USD", "NVDA-USD", "MU-USD"] {
            let report = run_native_agents(
                sym,
                "Strategy: DRBT-Grid | Interval: 5m | lookback=16, intervals=4, SL=3.0%, TP=2.0%",
                &cfg,
            )
            .unwrap_or_else(|e| panic!("live_native_agents_smoke_test failed for {sym}: {e}"));
            assert!(!report.decision.is_empty());
            println!("=== {} ===\n{}\n", report.ticker, report.decision);
        }
    }
}
