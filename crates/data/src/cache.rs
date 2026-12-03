//! SQLite cache of bars so the terminal can paint instantly from disk on cold start
//! and refresh from the network afterwards.

use std::path::Path;

use anyhow::Result;
use rusqlite::{Connection, params};
use tr_core::{Bar, Timeframe};

pub struct BarCache {
    conn: Connection,
}

impl BarCache {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS bars (
                symbol TEXT NOT NULL, tf TEXT NOT NULL, ts INTEGER NOT NULL,
                o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL, c REAL NOT NULL, v REAL NOT NULL,
                PRIMARY KEY (symbol, tf, ts)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS qfex_symbols (
                symbol TEXT PRIMARY KEY, status TEXT NOT NULL, fetched_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS active_universe (
                symbol TEXT PRIMARY KEY,
                updated_ts INTEGER NOT NULL
            ) WITHOUT ROWID;",
        )?;
        Ok(Self { conn })
    }

    pub fn replace_qfex_symbols(&mut self, symbols: &[String], fetched_at: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM qfex_symbols", [])?;
        for symbol in symbols {
            tx.execute(
                "INSERT INTO qfex_symbols(symbol,status,fetched_at) VALUES (?1,'ACTIVE',?2)",
                params![symbol, fetched_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn store(&mut self, symbol: &str, tf: Timeframe, bars: &[Bar]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO bars (symbol, tf, ts, o, h, l, c, v) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (symbol, tf, ts) DO UPDATE SET o = excluded.o, h = excluded.h, l = excluded.l,
                   c = excluded.c, v = excluded.v
                 WHERE bars.ts >= (strftime('%s', 'now') - 120) OR excluded.tf != '1m'",
            )?;
            for b in bars {
                st.execute(params![symbol, tf.label(), b.ts, b.open, b.high, b.low, b.close, b.volume])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns the newest bar timestamp stored for `(symbol, tf)`, if any.
    pub fn latest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64> {
        self.conn
            .query_row("SELECT MAX(ts) FROM bars WHERE symbol = ?1 AND tf = ?2", params![symbol, tf.label()], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()
            .flatten()
    }

    /// Returns the earliest stored Unix timestamp (`MIN(ts)`) for `symbol` and `tf`, used for historical backfill.
    pub fn earliest_bar_ts(&self, symbol: &str, tf: Timeframe) -> Option<i64> {
        self.conn
            .query_row("SELECT MIN(ts) FROM bars WHERE symbol = ?1 AND tf = ?2", params![symbol, tf.label()], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()
            .flatten()
    }

    /// Returns the total number of stored bars for `symbol` and `tf`, used to check the `7,200`-bar backfill threshold.
    pub fn bar_count(&self, symbol: &str, tf: Timeframe) -> usize {
        self.conn
            .query_row("SELECT COUNT(*) FROM bars WHERE symbol = ?1 AND tf = ?2", params![symbol, tf.label()], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as usize
    }

    /// The most recent `limit` cached bars, ascending.
    pub fn load(&self, symbol: &str, tf: Timeframe, limit: usize) -> Result<Vec<Bar>> {
        let mut st = self.conn.prepare_cached(
            "SELECT ts, o, h, l, c, v FROM bars WHERE symbol = ?1 AND tf = ?2 ORDER BY ts DESC LIMIT ?3",
        )?;
        let mut bars: Vec<Bar> = st
            .query_map(params![symbol, tf.label(), limit as i64], |r| {
                Ok(Bar::new(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        bars.reverse();
        Ok(bars)
    }

    /// Persists the active QFEX single-stock universe in SQLite, excluding legacy/unlisted tickers (`ANT`, `OMH`).
    pub fn save_active_universe(&mut self, symbols: &[String]) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM active_universe", [])?;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO active_universe (symbol, updated_ts) VALUES (?1, ?2)
                 ON CONFLICT (symbol) DO UPDATE SET updated_ts = excluded.updated_ts",
            )?;
            for sym in symbols {
                let norm = crate::qfex::to_qfex_symbol(sym);
                if norm == "ANT-USD" || norm == "OMH-USD" {
                    continue;
                }
                st.execute(params![norm, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Loads the persisted active QFEX universe from SQLite, excluding `ANT-USD` and `OMH-USD`.
    pub fn load_active_universe(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached("SELECT symbol FROM active_universe ORDER BY symbol ASC")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows.flatten() {
            let norm = crate::qfex::to_qfex_symbol(&r);
            if norm != "ANT-USD" && norm != "OMH-USD" && !out.contains(&norm) {
                out.push(norm);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod universe_tests {
    use super::*;

    #[test]
    fn active_universe_persists_and_excludes_ant_omh() {
        let mut cache = BarCache::open_in_memory().unwrap();
        cache
            .save_active_universe(&["NVDA-USD".into(), "ANT-USD".into(), "OMH-USD".into(), "MRNA-USD".into()])
            .unwrap();
        let loaded = cache.load_active_universe().unwrap();
        assert_eq!(loaded, vec!["MRNA-USD".to_string(), "NVDA-USD".to_string()]);
    }

    #[test]
    fn latest_bar_ts_returns_max_ts_without_duplicates() {
        let mut cache = BarCache::open_in_memory().unwrap();
        let b1 = Bar::new(1_700_000_000, 100.0, 101.0, 99.0, 100.5, 10.0);
        let b2 = Bar::new(1_700_000_060, 100.5, 102.0, 100.0, 101.5, 12.0);
        cache.store("NVDA-USD", Timeframe::M1, &[b1, b2]).unwrap();
        // Upserting the same timestamp updates in-place with zero duplicates.
        let b2_upd = Bar::new(1_700_000_060, 100.5, 102.5, 100.0, 102.0, 15.0);
        cache.store("NVDA-USD", Timeframe::M1, &[b2_upd]).unwrap();
        assert_eq!(cache.latest_bar_ts("NVDA-USD", Timeframe::M1), Some(1_700_000_060));
        assert_eq!(cache.load("NVDA-USD", Timeframe::M1, 10).unwrap().len(), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_and_load_recent() {
        let mut c = BarCache::open_in_memory().unwrap();
        let bars: Vec<Bar> = (0..50).map(|i| Bar::new(i * 60, 1.0, 2.0, 0.5, 1.5, 10.0)).collect();
        c.store("AAPL", Timeframe::M1, &bars).unwrap();
        c.store("AAPL", Timeframe::M1, &[Bar::new(49 * 60, 1.0, 3.0, 0.5, 2.5, 11.0)]).unwrap();
        let got = c.load("AAPL", Timeframe::M1, 10).unwrap();
        assert_eq!(got.len(), 10);
        assert_eq!(got[0].ts, 40 * 60);
        assert_eq!(got[9].close, 1.5);
        assert!(c.load("AAPL", Timeframe::M5, 10).unwrap().is_empty());
    }
}
