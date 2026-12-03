use crate::model::{StrategyParams, SymbolPaperConfig, TradingSystemConfig};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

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
        config.interval = config.interval.clamp(1, 9);
        Ok(config)
    } else {
        Ok(SymbolPaperConfig {
            symbol: tr_data::to_qfex_symbol(symbol),
            interval: 5,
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
