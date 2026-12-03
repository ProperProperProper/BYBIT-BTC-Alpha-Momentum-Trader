#!/usr/bin/env python3
"""
Fetches historical candles for ASX watchlist symbols (e.g. AU.CSL, AU.MQG, AU.WBC).
Persists cleanly to asx-terminal's bars.sqlite3.
"""

import json
import os
import sqlite3
import sys
import time
import urllib.request
from pathlib import Path
import pandas as pd

TERMINAL_DB = Path.home() / "Library/Application Support/asx-terminal/bars.sqlite3"

SYMBOLS = [
    "AU.CSL",
    "AU.MQG",
    "AU.WBC",
]

def clean_candle_frame(df: pd.DataFrame) -> pd.DataFrame:
    """
    Applies standard cleaning and validation pipeline:
    - Drops null values in OHLC
    - Validates strictly positive prices
    - Validates geometric OHLC integrity (high >= low, high >= max(open, close), low <= min(open, close))
    - Deduplicates on timestamp and sorts chronologically
    """
    if df is None or df.empty:
        return pd.DataFrame()

    x = df.copy()

    # Drop missing prices
    x = x.dropna(subset=["open", "high", "low", "close"])

    # Numeric conversion
    for col in ["open", "high", "low", "close", "volume"]:
        if col in x.columns:
            x[col] = pd.to_numeric(x[col], errors="coerce")

    # Filter strictly positive prices
    x = x[(x["open"] > 0) & (x["high"] > 0) & (x["low"] > 0) & (x["close"] > 0)]

    # Geometric OHLC validity
    x = x[
        (x["high"] >= x["low"]) &
        (x["high"] >= x[["open", "close"]].max(axis=1)) &
        (x["low"] <= x[["open", "close"]].min(axis=1))
    ]

    # Deduplicate time_key and sort
    x["time_key"] = pd.to_datetime(x["time_key"])
    x = x.sort_values("time_key").drop_duplicates("time_key")

    return x

def store_in_terminal_db(clean_df: pd.DataFrame, raw_symbol: str):
    """Stores candles into asx-terminal's bars.sqlite3."""
    if clean_df.empty:
        return 0

    TERMINAL_DB.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(TERMINAL_DB, timeout=30)
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("PRAGMA synchronous=NORMAL")
    conn.execute("""
        CREATE TABLE IF NOT EXISTS bars (
            symbol TEXT NOT NULL, tf TEXT NOT NULL, ts INTEGER NOT NULL,
            o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL, c REAL NOT NULL, v REAL NOT NULL,
            PRIMARY KEY (symbol, tf, ts)
        ) WITHOUT ROWID;
    """)

    bare_ticker = raw_symbol.replace("AU.", "")
    asx_key = f"{bare_ticker}.AX"
    keys_to_store = [raw_symbol, bare_ticker, asx_key]

    rows = []
    for row in clean_df.itertuples():
        ts = int(pd.Timestamp(row.time_key).timestamp())
        o = float(row.open)
        h = float(row.high)
        l = float(row.low)
        c = float(row.close)
        v = float(getattr(row, "volume", 0.0) or 0.0)

        for sym in keys_to_store:
            rows.append((sym, "1h", ts, o, h, l, c, v))

    cur = conn.cursor()
    cur.executemany("""
        INSERT INTO bars (symbol, tf, ts, o, h, l, c, v) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT (symbol, tf, ts) DO UPDATE SET
            o = excluded.o, h = excluded.h, l = excluded.l, c = excluded.c, v = excluded.v
    """, rows)
    conn.commit()
    conn.close()
    return len(clean_df)

def fetch_yahoo_bars(symbol: str) -> pd.DataFrame:
    """Fetches hourly bars from Yahoo Finance for an ASX symbol."""
    ticker = symbol.replace("AU.", "") + ".AX"
    url = f"https://query1.finance.yahoo.com/v8/finance/chart/{ticker}?range=2y&interval=1h"
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req, timeout=15) as resp:
        data = json.loads(resp.read().decode("utf-8"))

    result = data.get("chart", {}).get("result", [])
    if not result:
        return pd.DataFrame()

    timestamps = result[0].get("timestamp", [])
    indicators = result[0].get("indicators", {}).get("quote", [{}])[0]
    opens = indicators.get("open", [])
    highs = indicators.get("high", [])
    lows = indicators.get("low", [])
    closes = indicators.get("close", [])
    volumes = indicators.get("volume", [])

    rows = []
    for ts, o, h, l, c, v in zip(timestamps, opens, highs, lows, closes, volumes):
        if None not in (ts, o, h, l, c):
            rows.append({
                "time_key": pd.to_datetime(ts, unit="s"),
                "open": o,
                "high": h,
                "low": l,
                "close": c,
                "volume": v or 0.0,
            })

    return pd.DataFrame(rows)

def main():
    print("Fetching ASX Alpha Momentum history...")
    total_candles = 0

    for idx, symbol in enumerate(SYMBOLS, 1):
        print(f"[{idx}/{len(SYMBOLS)}] Fetching history for {symbol}...")
        try:
            raw_data = fetch_yahoo_bars(symbol)
            if raw_data.empty:
                print(f"  FAILED to fetch {symbol}")
                continue

            clean_df = clean_candle_frame(raw_data)
            n_term = store_in_terminal_db(clean_df, symbol)
            print(f"  {symbol}: {n_term} candles stored.")
            total_candles += n_term
        except Exception as e:
            print(f"  Error fetching {symbol}: {e}")

    print(f"\nSUCCESS: Ingested {total_candles} candles across {len(SYMBOLS)} symbols.")

if __name__ == "__main__":
    main()
