#!/usr/bin/env python3
"""
Fetches historical 1m candles for the US-QFEX watchlist (MRNA-USD, ANT-USD, NVDA-USD, MU-USD, SNDK-USD, OMH-USD, APP-USD).
Uses QFEX REST candles API first, with Yahoo Finance US equity fallback when a ticker is not listed on QFEX.
Persists cleanly to us-qfex-trader's bars.sqlite3.
"""

import json
import sqlite3
import urllib.request
from pathlib import Path
import pandas as pd

TERMINAL_DB = Path.home() / "Library/Application Support/us-qfex-trader/bars.sqlite3"

SYMBOLS = [
    "MRNA-USD",
    "ANT-USD",
    "NVDA-USD",
    "MU-USD",
    "SNDK-USD",
    "OMH-USD",
    "APP-USD",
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
    x = x.dropna(subset=["open", "high", "low", "close"])

    for col in ["open", "high", "low", "close", "volume"]:
        if col in x.columns:
            x[col] = pd.to_numeric(x[col], errors="coerce")

    x = x[(x["open"] > 0) & (x["high"] > 0) & (x["low"] > 0) & (x["close"] > 0)]
    x = x[
        (x["high"] >= x["low"])
        & (x["high"] >= x[["open", "close"]].max(axis=1))
        & (x["low"] <= x[["open", "close"]].min(axis=1))
    ]

    x["time_key"] = pd.to_datetime(x["time_key"])
    x = x.sort_values("time_key").drop_duplicates("time_key")
    return x


def store_in_terminal_db(clean_df: pd.DataFrame, qfex_symbol: str) -> int:
    """Stores 1m candles into us-qfex-trader's bars.sqlite3."""
    if clean_df.empty:
        return 0

    TERMINAL_DB.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(TERMINAL_DB, timeout=30)
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("PRAGMA synchronous=NORMAL")
    conn.execute(
        """
        CREATE TABLE IF NOT EXISTS bars (
            symbol TEXT NOT NULL, tf TEXT NOT NULL, ts INTEGER NOT NULL,
            o REAL NOT NULL, h REAL NOT NULL, l REAL NOT NULL, c REAL NOT NULL, v REAL NOT NULL,
            PRIMARY KEY (symbol, tf, ts)
        ) WITHOUT ROWID;
    """
    )

    bare_ticker = qfex_symbol.removesuffix("-USD")
    keys_to_store = [qfex_symbol, bare_ticker, f"US.{bare_ticker}"]

    rows = []
    for row in clean_df.itertuples():
        ts = int(pd.Timestamp(row.time_key).timestamp())
        o = float(row.open)
        h = float(row.high)
        l = float(row.low)
        c = float(row.close)
        v = float(getattr(row, "volume", 0.0) or 0.0)
        for sym in keys_to_store:
            rows.append((sym, "1m", ts, o, h, l, c, v))

    cur = conn.cursor()
    cur.executemany(
        """
        INSERT INTO bars (symbol, tf, ts, o, h, l, c, v) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT (symbol, tf, ts) DO UPDATE SET
            o = excluded.o, h = excluded.h, l = excluded.l, c = excluded.c, v = excluded.v
    """,
        rows,
    )
    conn.commit()
    conn.close()
    return len(clean_df)


def fetch_qfex_bars(symbol: str) -> pd.DataFrame:
    """Fetches 1m bars from QFEX REST candles endpoint."""
    url = f"https://api.qfex.com/candles/{symbol}?interval=1min&limit=2000"
    req = urllib.request.Request(url, headers={"User-Agent": "US-QFEX-Alpha-Momentum-Trader/1.0"})
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except Exception:
        return pd.DataFrame()

    candles = data.get("candles", [])
    rows = []
    for c in candles:
        try:
            ts_raw = int(c.get("time") or 0)
            ts = ts_raw // 1000 if ts_raw > 10_000_000_000 else ts_raw
            rows.append(
                {
                    "time_key": pd.to_datetime(ts, unit="s"),
                    "open": float(c["open"]),
                    "high": float(c["high"]),
                    "low": float(c["low"]),
                    "close": float(c["close"]),
                    "volume": float(c.get("volume", 0.0) or 0.0),
                }
            )
        except Exception:
            continue
    return pd.DataFrame(rows)


def fetch_yahoo_us_bars(symbol: str) -> pd.DataFrame:
    """Fallback: fetches 1m bars from Yahoo Finance for US equities."""
    ticker = symbol.removesuffix("-USD").removeprefix("US.")
    url = f"https://query1.finance.yahoo.com/v8/finance/chart/{ticker}?range=5d&interval=1m"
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
            rows.append(
                {
                    "time_key": pd.to_datetime(ts, unit="s"),
                    "open": o,
                    "high": h,
                    "low": l,
                    "close": c,
                    "volume": v or 0.0,
                }
            )

    return pd.DataFrame(rows)


def main():
    print("Fetching US-QFEX Alpha Momentum 1m history...")
    total_candles = 0

    for idx, symbol in enumerate(SYMBOLS, 1):
        print(f"[{idx}/{len(SYMBOLS)}] Fetching 1m history for {symbol}...")
        try:
            raw_data = fetch_qfex_bars(symbol)
            source = "QFEX"
            if raw_data.empty:
                raw_data = fetch_yahoo_us_bars(symbol)
                source = "Yahoo US fallback"
            if raw_data.empty:
                print(f"  FAILED to fetch {symbol}")
                continue

            clean_df = clean_candle_frame(raw_data)
            n_term = store_in_terminal_db(clean_df, symbol)
            print(f"  {symbol} ({source}): {n_term} candles stored.")
            total_candles += n_term
        except Exception as e:
            print(f"  Error fetching {symbol}: {e}")

    print(f"\nSUCCESS: Ingested {total_candles} candles across {len(SYMBOLS)} symbols.")


if __name__ == "__main__":
    main()
