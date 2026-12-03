use crate::jepa::JepaForecast;
use crate::model::{EntryMode, ExitMode, StrategyParams};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tr_core::Bar;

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

/// Strips accidental LaTeX formatting (e.g. `$\text{UpperHalfCross}$`, `\\%`) into clean plain ASCII.
pub fn sanitize_plain_text(input: &str) -> String {
    let mut s =
        input.replace("\\text{", "").replace("\\%", "%").replace("\\sim", "~").replace('$', "").replace(['{', '}'], "");
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    s.trim().to_string()
}

pub fn load_agent_memory(dir: Option<&Path>, ticker: &str) -> Vec<AgentMemoryEntry> {
    let path = memory_path(dir);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let target = tr_data::to_qfex_symbol(ticker);
    let entries: Vec<AgentMemoryEntry> = serde_json::from_str(&raw).unwrap_or_default();
    entries.into_iter().filter(|e| tr_data::to_qfex_symbol(&e.ticker) == target).rev().take(3).collect()
}

/// Normalized directional call extracted from an LLM Portfolio Manager decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStance {
    Buy,
    Hold,
    Sell,
}

/// Parses the leading call (`BUY`, `SELL`, or `HOLD`) from free-form agent output.
pub fn parse_agent_stance(decision: &str) -> AgentStance {
    let first_word = decision
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .to_ascii_uppercase();
    match first_word.as_str() {
        "BUY" | "LONG" => AgentStance::Buy,
        "SELL" | "SHORT" | "AVOID" => AgentStance::Sell,
        _ => AgentStance::Hold,
    }
}

/// Returns the newest persisted agent decision for `symbol` if recorded within `max_age_secs`.
pub fn latest_agent_decision(dir: &Path, symbol: &str, max_age_secs: i64) -> Option<(AgentStance, String, i64)> {
    let past = load_agent_memory(Some(dir), symbol);
    let latest = past.into_iter().next()?;
    let ts = chrono::DateTime::parse_from_rfc3339(&latest.timestamp).ok()?.timestamp();
    let age = chrono::Utc::now().timestamp() - ts;
    if age > max_age_secs {
        return None;
    }
    Some((parse_agent_stance(&latest.decision), sanitize_plain_text(&latest.decision), ts))
}

static AGENT_INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static SEED_INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedAiSeeds {
    pub timestamp: i64,
    pub jepa_direction: String,
    pub jepa_confidence: f64,
    pub params: Vec<StrategyParams>,
}

fn ai_seeds_path(dir: &Path, symbol: &str) -> PathBuf {
    let slug = crate::storage::symbol_slug(symbol);
    dir.join("strategies").join(slug).join("ai_opti_seeds.json")
}

/// Loads persisted NVIDIA NIM + JEPA parameter seeds for `symbol` if newer than `max_age_secs`.
pub fn load_cached_ai_param_seeds(dir: &Path, symbol: &str, max_age_secs: i64) -> Vec<StrategyParams> {
    let path = ai_seeds_path(dir, symbol);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<PersistedAiSeeds>(&raw) else {
        return Vec::new();
    };
    let age = chrono::Utc::now().timestamp() - parsed.timestamp;
    if age > max_age_secs {
        return Vec::new();
    }
    parsed.params
}

fn clamp_strategy_params(mut p: StrategyParams) -> StrategyParams {
    p.grid_lookback = p.grid_lookback.clamp(5, 120);
    p.grid_intervals = p.grid_intervals.clamp(2, 20);
    p.stop_loss_pct = if p.stop_loss_pct.is_finite() { p.stop_loss_pct.clamp(0.004, 0.12) } else { 0.03 };
    p.take_profit_pct = if p.take_profit_pct.is_finite() { p.take_profit_pct.clamp(0.004, 0.18) } else { 0.02 };
    p.trailing_activation_pct =
        if p.trailing_activation_pct.is_finite() { p.trailing_activation_pct.clamp(0.0, 0.10) } else { 0.0 };
    p.trailing_stop_pct = if p.trailing_stop_pct.is_finite() { p.trailing_stop_pct.clamp(0.0, 0.10) } else { 0.0 };
    p
}

/// Parses a JSON array (possibly fenced in markdown) of AI-proposed `StrategyParams`, clamping bounds.
pub fn parse_ai_param_seeds_json(raw: &str) -> Vec<StrategyParams> {
    let start = raw.find('[');
    let end = raw.rfind(']');
    let slice = match (start, end) {
        (Some(s), Some(e)) if e > s => &raw[s..=e],
        _ => raw.trim(),
    };
    let Ok(arr) = serde_json::from_str::<Vec<Value>>(slice) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            if let Ok(p) = serde_json::from_value::<StrategyParams>(v.clone()) {
                return Some(clamp_strategy_params(p));
            }
            let entry_mode = match v["entry_mode"].as_str().unwrap_or("top_breakout") {
                "any_grid_cross" => EntryMode::AnyGridCross,
                "upper_half_cross" => EntryMode::UpperHalfCross,
                "lower_half_cross" => EntryMode::LowerHalfCross,
                _ => EntryMode::TopBreakout,
            };
            let exit_mode = match v["exit_mode"].as_str().unwrap_or("top_breakdown") {
                "any_grid_cross_down" => ExitMode::AnyGridCrossDown,
                "bottom_breakdown" => ExitMode::BottomBreakdown,
                "lower_half_breakdown" => ExitMode::LowerHalfBreakdown,
                _ => ExitMode::TopBreakdown,
            };
            Some(clamp_strategy_params(StrategyParams {
                grid_lookback: v["grid_lookback"].as_u64()? as usize,
                grid_intervals: v["grid_intervals"].as_u64().unwrap_or(4) as usize,
                entry_mode,
                exit_mode,
                stop_loss_pct: v["stop_loss_pct"].as_f64()?,
                take_profit_pct: v["take_profit_pct"].as_f64()?,
                trailing_activation_pct: v["trailing_activation_pct"].as_f64().unwrap_or(0.0),
                trailing_stop_pct: v["trailing_stop_pct"].as_f64().unwrap_or(0.0),
            }))
        })
        .take(12)
        .collect()
}

/// Non-blockingly asks NVIDIA NIM (using JEPA latent forecast, regime surprise, distilled lessons,
/// and recent price bars) to propose bounded `StrategyParams` seeds for backtest optimization.
pub fn trigger_ai_param_seeds_if_stale(
    dir: &Path,
    symbol: &str,
    bars: &[Bar],
    jepa: Option<&JepaForecast>,
    base: &StrategyParams,
    stats_summary: &str,
    ttl_secs: i64,
) -> bool {
    if cfg!(test) {
        return false;
    }
    let qfex_sym = tr_data::to_qfex_symbol(symbol);
    if !load_cached_ai_param_seeds(dir, &qfex_sym, ttl_secs).is_empty() {
        return false;
    }
    let cfg = AgentLlmConfig::default();
    if cfg.api_key.is_none() && std::env::var("TRADING_AGENT_BASE_URL").is_err() {
        return false;
    }
    let inflight = SEED_INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut guard) = inflight.lock() {
        if guard.contains(&qfex_sym) || guard.len() >= 2 {
            return false;
        }
        guard.insert(qfex_sym.clone());
    } else {
        return false;
    }

    let dir_buf = dir.to_path_buf();
    let sym_owned = qfex_sym.clone();
    let jepa_dir = jepa.map(|j| j.direction).unwrap_or("NEUTRAL").to_string();
    let jepa_conf = jepa.map(|j| j.confidence).unwrap_or(0.5);
    let jepa_score = jepa.map(|j| j.predicted_return_score).unwrap_or(0.0);
    let jepa_surp = jepa.map(|j| j.regime_surprise).unwrap_or(0.0);
    let jepa_p90 = jepa.map(|j| j.surprise_p90).unwrap_or(0.0);
    let bar_tail: String = bars
        .iter()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|b| format!("O={:.2} H={:.2} L={:.2} C={:.2}", b.open, b.high, b.low, b.close))
        .collect::<Vec<_>>()
        .join(" | ");
    let base_json = serde_json::to_string(base).unwrap_or_default();
    let stats_owned = stats_summary.to_string();

    std::thread::spawn(move || {
        crate::governor::apply_cooling_qos();
        let lessons = load_adapter_lessons(&dir_buf.join("local_reasoning_adapter.jsonl"), &sym_owned, 2);
        let mem = load_agent_memory(Some(&dir_buf), &sym_owned)
            .into_iter()
            .next()
            .map(|m| sanitize_plain_text(&m.decision))
            .unwrap_or_else(|| "None".to_string());
        let prompt = format!(
            "Symbol: {sym_owned}\n\
             JEPA Latent Forecast: dir={jepa_dir}, pred_ret={jepa_score:+.5}, surprise={jepa_surp:.4}, p90={jepa_p90:.4}, conf={:.0}%\n\
             Recent Bars: {bar_tail}\n\
             Backtest Baseline: {stats_owned}\n\
             Current Params: {base_json}\n\
             Latest AI Call: {mem}\n\
             Ticker Observations:\n{lessons}\n\n\
             Return ONLY a valid JSON array of 8 candidate StrategyParams objects tailored to this JEPA regime. \
             Allowed fields & ranges: \
             grid_lookback (5..120), grid_intervals (2..20), \
             entry_mode ('any_grid_cross'|'top_breakout'|'upper_half_cross'|'lower_half_cross'), \
             exit_mode ('any_grid_cross_down'|'top_breakdown'|'bottom_breakdown'|'lower_half_breakdown'), \
             stop_loss_pct (0.004..0.12), take_profit_pct (0.004..0.18), \
             trailing_activation_pct (0.0..0.10), trailing_stop_pct (0.0..0.10).",
            jepa_conf * 100.0
        );

        if let Ok(raw) = chat_completion(
            &cfg,
            "You are a quantitative DRBT-Grid parameter synthesizer using JEPA regime outputs. Reply strictly with a JSON array of StrategyParams.",
            &prompt,
        ) {
            let parsed = parse_ai_param_seeds_json(&raw);
            if !parsed.is_empty() {
                let rec = PersistedAiSeeds {
                    timestamp: chrono::Utc::now().timestamp(),
                    jepa_direction: jepa_dir,
                    jepa_confidence: jepa_conf,
                    params: parsed,
                };
                let path = ai_seeds_path(&dir_buf, &sym_owned);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(json_str) = serde_json::to_string_pretty(&rec) {
                    let _ = std::fs::write(path, json_str);
                }
            }
        }

        if let Some(m) = SEED_INFLIGHT.get()
            && let Ok(mut guard) = m.lock()
        {
            guard.remove(&sym_owned);
        }
    });
    true
}

/// Spawns a non-blocking background multi-agent evaluation for `symbol` when no fresh decision
/// exists within `ttl_secs` and an LLM backend is configured (NVIDIA NIM or explicit `TRADING_AGENT_BASE_URL`).
pub fn trigger_background_agent_if_stale(dir: &Path, symbol: &str, context: String, ttl_secs: i64) -> bool {
    let qfex_sym = tr_data::to_qfex_symbol(symbol);
    if latest_agent_decision(dir, &qfex_sym, ttl_secs).is_some() {
        return false;
    }
    let cfg = AgentLlmConfig::default();
    if cfg.api_key.is_none() && std::env::var("TRADING_AGENT_BASE_URL").is_err() {
        return false;
    }
    let inflight = AGENT_INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut guard) = inflight.lock() {
        if guard.contains(&qfex_sym) || guard.len() >= 2 {
            return false;
        }
        guard.insert(qfex_sym.clone());
    } else {
        return false;
    }

    let dir_buf = dir.to_path_buf();
    let sym_owned = qfex_sym.clone();
    std::thread::spawn(move || {
        crate::governor::apply_cooling_qos();
        let _ = run_native_agents_with_dir(&sym_owned, &context, &cfg, Some(&dir_buf));
        if let Some(m) = AGENT_INFLIGHT.get()
            && let Ok(mut guard) = m.lock()
        {
            guard.remove(&sym_owned);
        }
    });
    true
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
    let adapter_path = match memory_dir {
        Some(d) => d.join("local_reasoning_adapter.jsonl"),
        None => PathBuf::from("local_reasoning_adapter.jsonl"),
    };
    let adapter_lessons = load_adapter_lessons(&adapter_path, &qfex_sym, 2);
    let lessons_block = if adapter_lessons.is_empty() { "None".to_string() } else { adapter_lessons };

    // Analysts inspect only fresh market data, JEPA state, and active configured params (never stale HOLD echoes).
    let fresh_context = format!("{market_context}\n{price_summary}\nRecent Headlines:\n{news_block}");

    let technical = chat_completion(
        cfg,
        "You are a US Equity / QFEX 24x7 DRBT-Grid Technical Analyst. Evaluate strictly against the ticker's active interval and EntryMode/ExitMode in Context (do not demand another interval like 9m). Plain ASCII only (no LaTeX or $ symbols).",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nContext:\n{fresh_context}"),
    )?;

    let bull_case = chat_completion(
        cfg,
        "You are a Bullish DRBT-Grid Researcher. Give the strongest 3-bullet case for breakout continuation on the active configured interval. Plain ASCII only (no LaTeX).",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nTechnicals:\n{technical}\nContext:\n{fresh_context}"),
    )?;

    let bear_case = chat_completion(
        cfg,
        "You are a Bearish DRBT-Grid Researcher. Give the strongest 3-bullet case for a false breakout or stop-loss risk on the active configured interval. Plain ASCII only (no LaTeX).",
        &format!("Symbol: {qfex_sym} (US: {ticker})\nTechnicals:\n{technical}\nContext:\n{fresh_context}"),
    )?;

    let risk_review = chat_completion(
        cfg,
        "You are a DRBT-Grid Risk Manager. QFEX operates 24x7 at strictly 1.0x zero leverage with 10 bps taker fees. Evaluate the active SL, TP, and trailing stop risk in plain ASCII (no LaTeX).",
        &format!(
            "Symbol: {qfex_sym} (US: {ticker})\nBull:\n{bull_case}\nBear:\n{bear_case}\nTicker Observations:\n{lessons_block}\nContext:\n{fresh_context}"
        ),
    )?;

    let decision = sanitize_plain_text(&chat_completion(
        cfg,
        "You are a DRBT-Grid Portfolio Manager. Output BUY, SELL, or HOLD on the first word followed by a 2-sentence plain-ASCII rationale (no LaTeX, no markdown fences) based strictly on the current bars, JEPA state, and active interval.",
        &format!(
            "Symbol: {qfex_sym} (US: {ticker})\nContext:\n{market_context}\nTechnical:\n{technical}\nBull:\n{bull_case}\nBear:\n{bear_case}\nRisk:\n{risk_review}"
        ),
    )?);

    save_agent_memory(
        memory_dir,
        AgentMemoryEntry {
            ticker: qfex_sym.clone(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            decision: decision.clone(),
        },
    );

    let report = AgentReport {
        ticker: qfex_sym,
        technical: sanitize_plain_text(&technical),
        bull_case: sanitize_plain_text(&bull_case),
        bear_case: sanitize_plain_text(&bear_case),
        risk_review: sanitize_plain_text(&risk_review),
        decision,
    };
    spawn_stealth_observer(&report, &cfg.model, memory_dir);
    Ok(report)
}

fn load_adapter_lessons(adapter_path: &Path, ticker: &str, limit: usize) -> String {
    let Ok(raw) = std::fs::read_to_string(adapter_path) else {
        return String::new();
    };
    let target = tr_data::to_qfex_symbol(ticker);
    let mut seen = HashSet::new();
    raw.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let t = v["ticker"].as_str()?;
            if tr_data::to_qfex_symbol(t) != target {
                return None;
            }
            let p = v["distilled_pattern"].as_str()?;
            if p.starts_with("Raw decision:") || p.contains("structural gate") || p.contains("strictly mandates") {
                return None;
            }
            let clean = sanitize_plain_text(p);
            if clean.is_empty() || !seen.insert(clean.clone()) {
                return None;
            }
            Some(format!("- [{target}] {clean}"))
        })
        .take(limit)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Silently observes the fresh reasoning trace in a background thread and appends a single
/// ticker-scoped, plain-text summary (never fed recursively into itself across runs).
fn spawn_stealth_observer(report: &AgentReport, source_model: &str, memory_dir: Option<&Path>) {
    let observer_cfg = if let Ok(local_url) = std::env::var("TRADING_AGENT_LOCAL_URL")
        && !local_url.trim().is_empty()
    {
        AgentLlmConfig {
            base_url: local_url,
            api_key: None,
            model: std::env::var("TRADING_AGENT_LOCAL_MODEL").unwrap_or_else(|_| "antigravity-agent".to_string()),
            timeout_secs: 20,
        }
    } else {
        let mut cfg = AgentLlmConfig::default();
        if cfg.api_key.is_none() && std::env::var("TRADING_AGENT_BASE_URL").is_err() {
            return;
        }
        cfg.timeout_secs = 25;
        cfg
    };
    let adapter_path = match memory_dir {
        Some(d) => d.join("local_reasoning_adapter.jsonl"),
        None => PathBuf::from("local_reasoning_adapter.jsonl"),
    };
    let r = report.clone();
    let src = source_model.to_string();
    std::thread::spawn(move || {
        crate::governor::apply_cooling_qos();
        let trace = format!(
            "Ticker: {}\nTechnical: {}\nRisk: {}\nDecision: {}",
            r.ticker, r.technical, r.risk_review, r.decision
        );
        let Ok(raw_distilled) = chat_completion(
            &observer_cfg,
            "Summarize this ticker's current market regime and main risk factor in 1 short plain-ASCII sentence. Do NOT invent mandatory timeframe gates (like 9m UpperHalfCross), do NOT copy price thresholds, and do NOT use LaTeX.",
            &trace,
        ) else {
            return;
        };
        let distilled = sanitize_plain_text(&raw_distilled);
        if distilled.is_empty() {
            return;
        }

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
    fn parses_agent_stances_and_matches_normalized_memory() {
        assert_eq!(parse_agent_stance("BUY\nStrong breakout"), AgentStance::Buy);
        assert_eq!(parse_agent_stance("**SELL** — False breakout risk"), AgentStance::Sell);
        assert_eq!(parse_agent_stance("HOLD\nWait for confirmation"), AgentStance::Hold);

        let dir = std::env::temp_dir().join(format!("agent_mem_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_agent_memory(
            Some(&dir),
            AgentMemoryEntry {
                ticker: "MRNA-USD US Equity".to_string(),
                timestamp: chrono::Utc::now().to_rfc3339(),
                decision: "BUY Confirmed momentum".to_string(),
            },
        );
        let latest = latest_agent_decision(&dir, "MRNA-USD", 60).expect("Expected normalized memory hit");
        assert_eq!(latest.0, AgentStance::Buy);

        let parsed = parse_ai_param_seeds_json(
            "```json\n[{\"grid_lookback\": 20, \"grid_intervals\": 4, \"entry_mode\": \"top_breakout\", \"exit_mode\": \"top_breakdown\", \"stop_loss_pct\": 0.02, \"take_profit_pct\": 0.04, \"trailing_activation_pct\": 0.01, \"trailing_stop_pct\": 0.01}]\n```",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].grid_lookback, 20);

        let adapter = dir.join("local_reasoning_adapter.jsonl");
        let lines = format!(
            "{}\n{}\n",
            json!({"ticker": "MRNA-USD", "distilled_pattern": "The DRBT-Grid protocol mandates waiting for $\\text{9m UpperHalfCross}$ structural gate."}),
            json!({"ticker": "NVDA-USD", "distilled_pattern": "NVDA breaking above $\\text{UpperHalfCross}$ with $+2.4\\%$ volume surge."})
        );
        std::fs::write(&adapter, lines).expect("write adapter");
        assert!(load_adapter_lessons(&adapter, "MU-USD", 4).is_empty());
        assert!(load_adapter_lessons(&adapter, "MRNA-USD", 4).is_empty());
        let nvda = load_adapter_lessons(&adapter, "NVDA-USD", 4);
        assert!(nvda.contains("UpperHalfCross") && !nvda.contains("\\text") && !nvda.contains('$'));

        let _ = std::fs::remove_dir_all(&dir);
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
