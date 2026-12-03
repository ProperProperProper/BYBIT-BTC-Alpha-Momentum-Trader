use crate::model::{BacktestResult, DEFAULT_TESTING_BALANCE, StrategyParams, SymbolPaperConfig, TradingSystemConfig};
use crate::optimizer::STRATEGY_INTERVALS;
use anyhow::{Context, Result};
use rusqlite::params;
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

/// A profitable parameter set retained for warm-starting future optimization runs.
#[derive(Debug, Clone)]
pub struct ProfitableParamSeed {
    pub interval: usize,
    pub params: StrategyParams,
    pub return_pct: f64,
    pub total_trades: usize,
}

fn open_param_db(root: &Path) -> Result<rusqlite::Connection> {
    let path = root.join("bars.sqlite3");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = rusqlite::Connection::open(path)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS profitable_strategy_params (
            symbol TEXT NOT NULL, interval INTEGER NOT NULL, params_json TEXT NOT NULL,
            return_pct REAL NOT NULL, total_trades INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            PRIMARY KEY(symbol, interval, params_json)
        );",
    )?;
    Ok(conn)
}

pub fn save_profitable_params(
    root: &Path,
    symbol: &str,
    interval: usize,
    params_value: &StrategyParams,
    res: &BacktestResult,
) -> Result<()> {
    if res.total_trades == 0 || !res.total_return_pct.is_finite() || res.total_return_pct <= 0.0 {
        return Ok(());
    }
    let conn = open_param_db(root)?;
    let json = serde_json::to_string(params_value)?;
    conn.execute(
        "INSERT INTO profitable_strategy_params(symbol, interval, params_json, return_pct, total_trades, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, unixepoch())
         ON CONFLICT(symbol, interval, params_json) DO UPDATE SET
           return_pct = MAX(return_pct, excluded.return_pct),
           total_trades = MAX(total_trades, excluded.total_trades),
           updated_at = excluded.updated_at",
        params![tr_data::to_qfex_symbol(symbol), interval as i64, json, res.total_return_pct, res.total_trades as i64],
    )?;
    Ok(())
}

pub fn load_profitable_params(root: &Path, symbol: &str, limit: usize) -> Vec<ProfitableParamSeed> {
    let Ok(conn) = open_param_db(root) else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare(
        "SELECT interval, params_json, return_pct, total_trades FROM profitable_strategy_params
         WHERE symbol = ?1 AND return_pct > 0 ORDER BY return_pct DESC, total_trades DESC LIMIT ?2",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![tr_data::to_qfex_symbol(symbol), limit as i64], |row| {
        let raw: String = row.get(1)?;
        let parsed = serde_json::from_str::<StrategyParams>(&raw)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?;
        Ok(ProfitableParamSeed {
            interval: row.get::<_, i64>(0)? as usize,
            params: parsed,
            return_pct: row.get(2)?,
            total_trades: row.get::<_, i64>(3)? as usize,
        })
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

#[cfg(test)]
mod profitable_seed_tests {
    use super::*;
    use crate::model::StrategyParams;
    use tr_core::Bar;

    #[test]
    fn profitable_params_round_trip_through_bars_db() {
        let root = std::env::temp_dir().join(format!("qfex_seed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut result = crate::backtest::run_backtest(
            "MRNA-USD",
            4,
            &[Bar::new(0, 100.0, 101.0, 99.0, 100.5, 1.0); 40],
            &StrategyParams::default(),
            100.0,
            0.95,
            2.0,
            0.0,
        );
        result.total_trades = 3;
        result.total_return_pct = 2.5;
        save_profitable_params(&root, "MRNA-USD", 4, &StrategyParams::default(), &result).unwrap();
        let seeds = load_profitable_params(&root, "MRNA-USD", 10);
        assert_eq!(seeds.len(), 1);
        assert_eq!(seeds[0].interval, 4);
        let _ = std::fs::remove_dir_all(root);
    }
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
