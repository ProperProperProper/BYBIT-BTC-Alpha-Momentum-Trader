use crate::model::{BacktestResult, DEFAULT_TESTING_BALANCE, StrategyParams, SymbolPaperConfig, TradingSystemConfig};
use crate::optimizer::STRATEGY_INTERVALS;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BacktestStatsRecord {
    pub interval: usize,
    pub return_pct: f64,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub total_trades: usize,
    pub cum_pnl_usd: f64,
}

type StatsCacheMap = HashMap<(PathBuf, String), (Instant, Option<BacktestStatsRecord>)>;

static STATS_CACHE: OnceLock<Mutex<StatsCacheMap>> = OnceLock::new();

pub fn save_backtest_stats(root: &Path, symbol: &str, res: &BacktestResult) -> Result<()> {
    let slug = symbol_slug(symbol);
    let dir = root.join("strategies").join(&slug);
    std::fs::create_dir_all(&dir)?;
    let cum_pnl_usd = if res.ending_equity > 0.0 {
        res.ending_equity - DEFAULT_TESTING_BALANCE
    } else {
        DEFAULT_TESTING_BALANCE * (res.total_return_pct / 100.0)
    };
    let rec = BacktestStatsRecord {
        interval: res.interval,
        return_pct: res.total_return_pct,
        win_rate: res.win_rate,
        profit_factor: res.profit_factor,
        total_trades: res.total_trades,
        cum_pnl_usd,
    };
    std::fs::write(dir.join("backtest_stats.json"), serde_json::to_string_pretty(&rec)?)?;
    if let Ok(mut guard) = STATS_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        guard.insert((root.to_path_buf(), slug), (Instant::now(), Some(rec)));
    }
    Ok(())
}

pub fn load_backtest_stats(root: &Path, symbol: &str) -> Option<BacktestStatsRecord> {
    let slug = symbol_slug(symbol);
    let path = root.join("strategies").join(slug).join("backtest_stats.json");
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Cached loader for 60fps UI rendering paths (refreshes at most every 2s).
pub fn load_backtest_stats_cached(root: &Path, symbol: &str) -> Option<BacktestStatsRecord> {
    let slug = symbol_slug(symbol);
    let key = (root.to_path_buf(), slug);
    let cache = STATS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = guard.get(&key)
        && ts.elapsed() < Duration::from_secs(2)
    {
        return cached.clone();
    }
    let loaded = load_backtest_stats(root, symbol);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, (Instant::now(), loaded.clone()));
    }
    loaded
}

/// Maps any US/QFEX symbol representation (`"MRNA-USD"`, `"US.MRNA"`, `"MRNA US Equity"`, `"MRNA"`)
/// to its canonical strategy folder slug (`"US-MRNA"`).
pub fn symbol_slug(symbol: &str) -> String {
    let bare = tr_data::from_qfex_symbol(symbol);
    format!("US-{bare}")
}

pub fn slug_to_symbol(slug: &str) -> String {
    let clean = slug.strip_prefix("US-").unwrap_or(slug);
    tr_data::to_qfex_symbol(clean)
}

pub fn load_trading_system(root: &Path) -> Result<TradingSystemConfig> {
    let path = root.join("trading_system.json");
    if path.exists() {
        let content = std::fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
        let mut config: TradingSystemConfig =
            serde_json::from_str(&content).with_context(|| format!("failed to parse {}", path.display()))?;
        config.active_symbols.retain(|s| {
            let u = s.trim().to_ascii_uppercase();
            !u.starts_with("AU.") && !u.ends_with(".AX") && !u.ends_with(" AU EQUITY")
        });
        Ok(config)
    } else {
        Ok(TradingSystemConfig::default())
    }
}

pub fn save_trading_system(root: &Path, config: &TradingSystemConfig) -> Result<()> {
    let path = root.join("trading_system.json");
    let content = serde_json::to_string_pretty(config)?;
    std::fs::write(&path, content)?;
    Ok(())
}

pub fn strategy_path(root: &Path, symbol: &str) -> PathBuf {
    let slug = symbol_slug(symbol);
    root.join("strategies").join(slug).join("paper.json")
}

pub fn load_symbol_strategy(root: &Path, symbol: &str) -> Result<SymbolPaperConfig> {
    let path = strategy_path(root, symbol);
    if path.exists() {
        let content = std::fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
        let mut config: SymbolPaperConfig =
            serde_json::from_str(&content).with_context(|| format!("failed to parse {}", path.display()))?;
        config.interval = crate::optimizer::normalize_strategy_interval(config.interval);
        Ok(config)
    } else {
        Ok(SymbolPaperConfig {
            symbol: tr_data::to_qfex_symbol(symbol),
            interval: STRATEGY_INTERVALS[0],
            mode: "PAPER".to_string(),
            params: StrategyParams::default(),
            run_id: "DEFAULT".to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        })
    }
}

pub fn save_symbol_strategy(root: &Path, config: &SymbolPaperConfig) -> Result<()> {
    let path = strategy_path(root, &config.symbol);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_string_pretty(config)?;
    std::fs::write(&path, content)?;
    Ok(())
}

pub fn list_configured_symbols(root: &Path) -> Vec<String> {
    let dir = root.join("strategies");
    let mut symbols = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir()
                && let Some(name) = entry.file_name().to_str()
                && !name.starts_with("AU-")
            {
                symbols.push(slug_to_symbol(name));
            }
        }
    }
    symbols.sort();
    symbols
}
