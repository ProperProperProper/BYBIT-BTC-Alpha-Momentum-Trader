use crate::jepa::JepaForecast;
use crate::model::{EntryMode, ExitMode, StrategyParams};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tr_core::Bar;

fn canonical_symbol(_symbol: &str) -> String {
    tr_data::BYBIT_SYMBOL.to_string()
}

/// Compatibility label for persisted agent records; it is always BTCUSDT.
pub fn to_us_ticker(_symbol: &str) -> String {
    tr_data::BYBIT_SYMBOL.to_string()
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

fn memory_db(dir: Option<&Path>) -> PathBuf {
    dir.map(|d| d.join("learning.sqlite3")).unwrap_or_else(|| PathBuf::from("learning.sqlite3"))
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
    let target = canonical_symbol(ticker);
    let Ok(conn) = rusqlite::Connection::open(memory_db(dir)) else { return Vec::new() };
    let _ = conn.execute_batch("CREATE TABLE IF NOT EXISTS agent_memory (id INTEGER PRIMARY KEY AUTOINCREMENT, ticker TEXT NOT NULL, timestamp TEXT NOT NULL, decision TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_agent_memory_ticker_ts ON agent_memory(ticker, timestamp DESC);");
    let Ok(mut stmt) =
        conn.prepare("SELECT ticker, timestamp, decision FROM agent_memory WHERE ticker = ?1 ORDER BY id DESC LIMIT 3")
    else {
        return Vec::new();
    };
    stmt.query_map([target], |row| {
        Ok(AgentMemoryEntry { ticker: row.get(0)?, timestamp: row.get(1)?, decision: row.get(2)? })
    })
    .ok()
    .into_iter()
    .flatten()
    .filter_map(Result::ok)
    .collect()
}

/// Normalized directional call extracted from an LLM Portfolio Manager decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStance {
    Buy,
    Hold,
    Sell,
}

/// Returns whether an AI stance confirms the requested position direction.
/// Longs require BUY; shorts require SELL. HOLD and opposite stances never pass.
pub fn stance_allows_direction(stance: AgentStance, short: bool) -> bool {
    matches!((short, stance), (true, AgentStance::Sell) | (false, AgentStance::Buy))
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
    if age < 0 || age > max_age_secs {
        return None;
    }
    Some((parse_agent_stance(&latest.decision), sanitize_plain_text(&latest.decision), ts))
}

/// Builds a causal AI stance mask for historical evaluation.  A decision is
/// eligible only after it was persisted and only for the configured freshness
/// window, so optimization cannot use a future or stale agent decision.
pub fn causal_ai_mask(dir: &Path, symbol: &str, bars: &[Bar], short: bool, max_age_secs: i64) -> Vec<bool> {
    let target = canonical_symbol(symbol);
    let Ok(conn) = rusqlite::Connection::open(memory_db(Some(dir))) else { return vec![false; bars.len()] };
    let Ok(mut stmt) =
        conn.prepare("SELECT timestamp, decision FROM agent_memory WHERE ticker = ?1 ORDER BY timestamp ASC, id ASC")
    else {
        return vec![false; bars.len()];
    };
    let decisions: Vec<(i64, AgentStance)> = stmt
        .query_map([target], |row| {
            let timestamp: String = row.get(0)?;
            let decision: String = row.get(1)?;
            Ok((
                chrono::DateTime::parse_from_rfc3339(&timestamp).map(|v| v.timestamp()).unwrap_or(0),
                parse_agent_stance(&decision),
            ))
        })
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|(ts, _)| *ts > 0)
        .collect();
    let mut cursor = 0usize;
    let mut latest: Option<(i64, AgentStance)> = None;
    bars.iter()
        .map(|bar| {
            while cursor < decisions.len() && decisions[cursor].0 <= bar.ts {
                latest = Some(decisions[cursor]);
                cursor += 1;
            }
            latest.is_some_and(|(ts, stance)| {
                bar.ts.saturating_sub(ts) <= max_age_secs && stance_allows_direction(stance, short)
            })
        })
        .collect()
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

fn balanced_direction_seeds(params: Vec<StrategyParams>) -> Vec<StrategyParams> {
    let mut seen = HashSet::new();
    let mut balanced = Vec::with_capacity(params.len() * 2);
    for seed in params {
        for direction in [crate::model::TradeDirection::Long, crate::model::TradeDirection::Short] {
            let mut candidate = seed.clone();
            candidate.direction = direction;
            let key = serde_json::to_string(&candidate).unwrap_or_default();
            if seen.insert(key) {
                balanced.push(candidate);
            }
        }
    }
    balanced
}

/// Loads persisted NVIDIA NIM + JEPA parameter seeds for `symbol` if newer than
/// `max_age_secs`, expanding every AI risk/grid proposal into both directions
/// so a long-biased or directionless model response cannot starve short testing.
pub fn load_cached_ai_param_seeds(dir: &Path, symbol: &str, max_age_secs: i64) -> Vec<StrategyParams> {
    let path = ai_seeds_path(dir, symbol);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<PersistedAiSeeds>(&raw) else {
        return Vec::new();
    };
    let age = chrono::Utc::now().timestamp() - parsed.timestamp;
    if age < 0 || age > max_age_secs {
        return Vec::new();
    }
    let balanced = balanced_direction_seeds(parsed.params.clone());
    if balanced.len() != parsed.params.len() {
        let mut normalized = parsed;
        normalized.params = balanced.clone();
        if let Ok(json_str) = serde_json::to_string_pretty(&normalized) {
            let _ = std::fs::write(ai_seeds_path(dir, symbol), json_str);
        }
    }
    balanced
}

fn clamp_strategy_params(mut p: StrategyParams) -> StrategyParams {
    p.grid_lookback = p.grid_lookback.clamp(5, 120);
    p.grid_intervals = p.grid_intervals.clamp(2, 20);
    p.stop_loss_pct = if p.stop_loss_pct.is_finite() { p.stop_loss_pct.clamp(0.004, 0.12) } else { 0.03 };
    p.take_profit_pct = if p.take_profit_pct.is_finite() { p.take_profit_pct.clamp(0.004, 0.18) } else { 0.02 };
    // Every BTC candidate must have an active trailing protection layer.
    p.trailing_activation_pct =
        if p.trailing_activation_pct.is_finite() { p.trailing_activation_pct.clamp(0.002, 0.10) } else { 0.005 };
    p.trailing_stop_pct = if p.trailing_stop_pct.is_finite() { p.trailing_stop_pct.clamp(0.002, 0.10) } else { 0.003 };
    p.min_rel_volume = if p.min_rel_volume.is_finite() { p.min_rel_volume.clamp(0.15, 3.0) } else { 0.25 };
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
                direction: match v["direction"].as_str().unwrap_or("long") {
                    "short" => crate::model::TradeDirection::Short,
                    _ => crate::model::TradeDirection::Long,
                },
                grid_lookback: v["grid_lookback"].as_u64()? as usize,
                grid_intervals: v["grid_intervals"].as_u64().unwrap_or(4) as usize,
                entry_mode,
                exit_mode,
                stop_loss_pct: v["stop_loss_pct"].as_f64()?,
                take_profit_pct: v["take_profit_pct"].as_f64()?,
                trailing_activation_pct: v["trailing_activation_pct"].as_f64().unwrap_or(0.005),
                trailing_stop_pct: v["trailing_stop_pct"].as_f64().unwrap_or(0.003),
                min_rel_volume: v["min_rel_volume"].as_f64().unwrap_or(0.25),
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
    let qfex_sym = canonical_symbol(symbol);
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
             direction ('long'|'short'), \
             stop_loss_pct (0.004..0.12), take_profit_pct (0.004..0.18), \
             trailing_activation_pct (0.002..0.10), trailing_stop_pct (0.002..0.10).",
            jepa_conf * 100.0
        );

        match chat_completion_with_max_tokens(
            &cfg,
            "You are a quantitative DRBT-Grid parameter synthesizer using JEPA regime outputs. Reply strictly with a JSON array of StrategyParams.",
            &prompt,
            2048,
        ) {
            Ok(raw) => {
                let parsed = balanced_direction_seeds(parse_ai_param_seeds_json(&raw));
                if parsed.is_empty() {
                    tracing::warn!(symbol = %sym_owned, "AI parameter seed response was invalid or truncated; seeds were not persisted");
                } else {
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
                    if let Ok(json_str) = serde_json::to_string_pretty(&rec)
                        && let Err(e) = std::fs::write(path, json_str)
                    {
                        tracing::warn!(symbol = %sym_owned, error = %e, "Failed to persist AI parameter seeds");
                    }
                }
            }
            Err(e) => tracing::warn!(symbol = %sym_owned, error = %e, "AI parameter seed request failed"),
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
pub fn trigger_background_agent_if_stale(
    dir: &Path,
    symbol: &str,
    context: String,
    ttl_secs: i64,
    short: bool,
) -> bool {
    let qfex_sym = canonical_symbol(symbol);
    if latest_agent_decision(dir, &qfex_sym, ttl_secs)
        .is_some_and(|(stance, _, _)| stance_allows_direction(stance, short))
    {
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
        if let Ok(report) = run_native_agents_with_dir(&sym_owned, &context, &cfg, Some(&dir_buf))
            && matches!(parse_agent_stance(&report.decision), AgentStance::Hold)
        {
            // The unified strategy must always choose a side. If the provider
            // violates the BUY/SELL-only contract, persist the requested signal
            // direction rather than leaving the paper engine in a HOLD deadlock.
            let forced = if short { "SELL" } else { "BUY" };
            save_agent_memory(
                Some(&dir_buf),
                AgentMemoryEntry {
                    ticker: sym_owned.clone(),
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    decision: format!(
                        "{forced} Direction selected by unified long/short fallback after provider returned HOLD"
                    ),
                },
            );
        }
        if let Some(m) = AGENT_INFLIGHT.get()
            && let Ok(mut guard) = m.lock()
        {
            guard.remove(&sym_owned);
        }
    });
    true
}

pub fn save_agent_memory(dir: Option<&Path>, entry: AgentMemoryEntry) {
    let path = memory_db(dir);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(conn) = rusqlite::Connection::open(path) else { return };
    let _ = conn.execute_batch("CREATE TABLE IF NOT EXISTS agent_memory (id INTEGER PRIMARY KEY AUTOINCREMENT, ticker TEXT NOT NULL, timestamp TEXT NOT NULL, decision TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_agent_memory_ticker_ts ON agent_memory(ticker, timestamp DESC);");
    let _ = conn.execute(
        "INSERT INTO agent_memory (ticker, timestamp, decision) VALUES (?1, ?2, ?3)",
        params![entry.ticker, entry.timestamp, entry.decision],
    );
    let _ = conn.execute(
        "DELETE FROM agent_memory WHERE id NOT IN (SELECT id FROM agent_memory ORDER BY id DESC LIMIT 500)",
        [],
    );
}

fn chat_completion(cfg: &AgentLlmConfig, system: &str, user: &str) -> Result<String, String> {
    chat_completion_with_max_tokens(cfg, system, user, 256)
}

fn chat_completion_with_max_tokens(
    cfg: &AgentLlmConfig,
    system: &str,
    user: &str,
    max_tokens: u64,
) -> Result<String, String> {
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
        "max_tokens": max_tokens,
        "chat_template_kwargs": { "enable_thinking": false }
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

/// Runs the native 4-stage multi-agent analysis pipeline for `symbol`, using
/// only persisted Bybit BTCUSDT context and past-decision memory.
pub fn run_native_agents_with_dir(
    symbol: &str,
    market_context: &str,
    cfg: &AgentLlmConfig,
    memory_dir: Option<&Path>,
) -> Result<AgentReport, String> {
    let qfex_sym = canonical_symbol(symbol);
    let adapter_path = match memory_dir {
        Some(d) => d.join("local_reasoning_adapter.jsonl"),
        None => PathBuf::from("local_reasoning_adapter.jsonl"),
    };
    let adapter_lessons = load_adapter_lessons(&adapter_path, &qfex_sym, 2);
    let lessons_block = if adapter_lessons.is_empty() { "None".to_string() } else { adapter_lessons };

    let fresh_context = market_context.to_string();

    let technical = chat_completion(
        cfg,
        "You are a Bybit BTCUSDT perpetual technical analyst. Evaluate strictly against the active interval and EntryMode/ExitMode in Context. Plain ASCII only.",
        &format!("Symbol: {qfex_sym}\nContext:\n{fresh_context}"),
    )?;

    let bull_case = chat_completion(
        cfg,
        "You are a Bullish DRBT-Grid Researcher. Give the strongest 3-bullet case for breakout continuation on the active configured interval. Plain ASCII only (no LaTeX).",
        &format!("Symbol: {qfex_sym}\nTechnicals:\n{technical}\nContext:\n{fresh_context}"),
    )?;

    let bear_case = chat_completion(
        cfg,
        "You are a Bearish DRBT-Grid Researcher. Give the strongest 3-bullet case for a false breakout or stop-loss risk on the active configured interval. Plain ASCII only (no LaTeX).",
        &format!("Symbol: {qfex_sym}\nTechnicals:\n{technical}\nContext:\n{fresh_context}"),
    )?;

    let risk_review = chat_completion(
        cfg,
        "You are a BTCUSDT perpetual risk manager. The local paper account models isolated 9x leverage and Bybit maker/taker fees. Evaluate active SL, TP, and trailing-stop risk.",
        &format!(
            "Symbol: {qfex_sym}\nBull:\n{bull_case}\nBear:\n{bear_case}\nPersisted BTC observations:\n{lessons_block}\nContext:\n{fresh_context}"
        ),
    )?;

    let decision = sanitize_plain_text(&chat_completion(
        cfg,
        "You are a DRBT-Grid Portfolio Manager for a unified long/short BTCUSDT strategy. Output BUY or SELL on the first word; HOLD is forbidden. Choose the stronger direction even when confidence is modest, then give a 2-sentence plain-ASCII rationale (no LaTeX, no markdown fences) based strictly on the current bars, JEPA state, and active interval.",
        &format!(
            "Symbol: {qfex_sym}\nContext:\n{market_context}\nTechnical:\n{technical}\nBull:\n{bull_case}\nBear:\n{bear_case}\nRisk:\n{risk_review}"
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
    let target = canonical_symbol(ticker);
    let mut seen = HashSet::new();
    raw.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            let t = v["ticker"].as_str()?;
            if canonical_symbol(t) != target {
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
    fn canonicalizes_every_input_to_bybit_btc() {
        assert_eq!(to_us_ticker("BTCUSDT"), tr_data::BYBIT_SYMBOL);
        assert_eq!(to_us_ticker("legacy-label"), tr_data::BYBIT_SYMBOL);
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
                ticker: "BTCUSDT".to_string(),
                timestamp: chrono::Utc::now().to_rfc3339(),
                decision: "BUY Confirmed momentum".to_string(),
            },
        );
        let latest = latest_agent_decision(&dir, "BTCUSDT", 60).expect("Expected normalized memory hit");
        assert_eq!(latest.0, AgentStance::Buy);

        assert!(stance_allows_direction(AgentStance::Buy, false));
        assert!(!stance_allows_direction(AgentStance::Sell, false));
        assert!(!stance_allows_direction(AgentStance::Hold, false));
        assert!(stance_allows_direction(AgentStance::Sell, true));
        assert!(!stance_allows_direction(AgentStance::Buy, true));
        assert!(!stance_allows_direction(AgentStance::Hold, true));

        let parsed = parse_ai_param_seeds_json(
            "```json\n[{\"grid_lookback\": 20, \"grid_intervals\": 4, \"entry_mode\": \"top_breakout\", \"exit_mode\": \"top_breakdown\", \"stop_loss_pct\": 0.02, \"take_profit_pct\": 0.04, \"trailing_activation_pct\": 0.01, \"trailing_stop_pct\": 0.01}]\n```",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].grid_lookback, 20);

        let protected = parse_ai_param_seeds_json(
            "[{\"grid_lookback\":20,\"grid_intervals\":4,\"entry_mode\":\"top_breakout\",\"exit_mode\":\"top_breakdown\",\"stop_loss_pct\":0.02,\"take_profit_pct\":0.04,\"trailing_activation_pct\":0.0,\"trailing_stop_pct\":0.0}]",
        );
        assert_eq!(protected[0].trailing_activation_pct, 0.002);
        assert_eq!(protected[0].trailing_stop_pct, 0.002);

        let adapter = dir.join("local_reasoning_adapter.jsonl");
        let lines = format!(
            "{}\n{}\n",
            json!({"ticker": "BTCUSDT", "distilled_pattern": "BTCUSDT momentum requires waiting for UpperHalfCross structural gate."}),
            json!({"ticker": "BTCUSDT", "distilled_pattern": "BTCUSDT breaking above UpperHalfCross with volume surge."})
        );
        std::fs::write(&adapter, lines).expect("write adapter");
        let lessons = load_adapter_lessons(&adapter, tr_data::BYBIT_SYMBOL, 4);
        assert!(lessons.contains("UpperHalfCross"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn future_dated_agent_decisions_are_not_fresh() {
        let dir = std::env::temp_dir().join(format!("agent_future_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let future = (chrono::Utc::now() + chrono::Duration::minutes(5)).to_rfc3339();
        save_agent_memory(
            Some(&dir),
            AgentMemoryEntry {
                ticker: tr_data::BYBIT_SYMBOL.to_string(),
                timestamp: future,
                decision: "SELL Future decision".to_string(),
            },
        );
        assert!(latest_agent_decision(&dir, tr_data::BYBIT_SYMBOL, 3600).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
