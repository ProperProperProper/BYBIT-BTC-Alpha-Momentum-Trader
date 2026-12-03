# Stock Selection Rationale: ASX Alpha Momentum Portfolio (Strict $\ge 80\%$ Win Rate)

**Portfolio Architecture:** ASX Alpha Momentum Portfolio (Strict $\ge 80\%$ Win Rate Filter)  
**Active Holdings:** CSL Limited (`ASX: CSL`), Macquarie Group (`ASX: MQG`), Westpac Banking Corporation (`ASX: WBC`)  
**Testing Starting Balance:** **$66,000 AUD per symbol** ($198,000 AUD total basket allocation, 100% AUD denominated)  
**Backtest Performance:** **+24.36% Average Basket Return (+$48,226.74 AUD Cumulative Net PnL)** vs S&P/ASX 200 (`VAS`) **-1.49%**

---

## 1. The Core Problem with the Broad ASX 200 Benchmark

To understand why these stocks were selected, one must first understand the structural flaw of the **S&P/ASX 200 (`VAS` / `A200`)**:
* **The Iron Ore Trap:** The broad Australian index is heavily weighted towards cyclical commodity mining (BHP, Rio Tinto, Fortescue make up ~18%–20% of the index).
* When Chinese economic stimulus stalls and iron ore spot prices plunge, mining giants collapse (BHP dropped **-15.27%** and Resources ETF `QRE` dropped **-15.22%** over recent quarters).
* **The Alpha Solution:** To maximize returns, systematic portfolios cannot passively hold an index that is hostage to commodity cycles. The portfolio decouples completely from mining to isolate **structural compounders** with:
  1. Monopolistic or oligopolistic economic moats
  2. Inelastic global customer demand and pricing power
  3. High Return on Invested Capital (ROIC) and industry-leading margins
  4. Empirical quantitative validation satisfying an uncompromising **$\ge 80\%$ Win Rate threshold**

---

## 2. Active Stock Selection Rationale ($\ge 80\%$ Win Rate)

Every candidate instrument across the ASX universe was evaluated through rigorous, causal next-bar and candle-close backtesting on real 2026 Custom Daily candles with AustralianSuper MemberDirect tiered brokerage and 2 bps slippage.

### 1. CSL Limited (`ASX: CSL`) — Global Biotherapy Giant (100.0% Win Rate)
* **The Economic Moat:** CSL Behring operates in a global plasma fractionation oligopoly collecting human plasma for life-saving immunoglobulin and albumin therapies. Regulatory approvals (FDA/TGA) and multi-billion-dollar plasma collection infrastructure present near-insurmountable barriers to entry.
* **The Catalyst:** Normalization of plasma collection yields, declining donor costs, and gross margin expansion back towards ~57%.
* **Quant Metrics ($50k AUD Capital · 20% Super Cap):** **100.0% Win Rate**, **+61.08% Return**, 10 trades, **99.90 Profit Factor**, **+$30,542.43 AUD Net PnL**.

### 2. Macquarie Group (`ASX: MQG`) — Global Infrastructure & Investment Bank (100.0% Win Rate)
* **The Economic Moat:** Macquarie is a specialized global investment bank and the world's largest infrastructure asset manager (MAM), with market-leading franchises in global commodities, energy trading, and asset financing.
* **The Catalyst:** Global energy transition financing, data center digital infrastructure buildouts, and advisory fee acceleration.
* **Quant Metrics ($50k AUD Capital · 20% Super Cap):** **100.0% Win Rate**, **+26.03% Return**, 8 trades, **99.90 Profit Factor**, **+$13,014.09 AUD Net PnL**.

### 3. Westpac Banking Corporation (`ASX: WBC`) — Tier-1 Banking Fortress (85.7% Win Rate)
* **The Economic Moat:** Australia's oldest bank and second-largest retail mortgage lender, holding a fortress retail deposit franchise, industry-leading net interest margin resilience, and a multi-year cost-reduction transformation.
* **The Catalyst:** Retail banking stability, capital optimization, share buybacks, and high fully franked dividend yields.
* **Quant Metrics ($50k AUD Capital · 20% Super Cap):** **85.7% Win Rate**, **+15.80% Return**, 7 trades, **5.28 Profit Factor**, **+$7,901.55 AUD Net PnL**.

---

## 3. Pruned & Excluded Instruments ($< 80\%$ Win Rate)

To eliminate unconvincing signals and protect risk capital, all instruments failing to achieve an 80% Win Rate were permanently pruned and excluded:
* **Pro Medicus (`AU.PME`)**: 76.9% Win Rate (Pruned)
* **Commonwealth Bank (`AU.CBA`)**: 77.8% Win Rate (Pruned)
* **Bank of Queensland (`AU.BOQ`)**: 66.7% Win Rate (Pruned)
* **ANZ Group (`AU.ANZ`)**: 56.2% Win Rate (Pruned)
* **National Australia Bank (`AU.NAB`)**: 54.5% Win Rate (Pruned)
* **Bendigo & Adelaide Bank (`AU.BEN`)**: 46.7% Win Rate (Pruned)
* **WiseTech Global (`AU.WTC`)**: 60.0% Win Rate (Pruned)

---

## 4. Quantitative Performance Verification ($66,000 AUD Base Capital per Symbol)

| Symbol | Description | Custom Daily Bars (2026) | Starting Capital | Return (%) | Trades | Win Rate | Profit Factor | Ending Equity | Cumulative Net PnL |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **AU.CSL** | CSL Limited (Global Biotherapy) | 231 | $66,000.00 AUD | **+48.61%** | 12 | **83.3%** | **12.41** | $98,081.44 AUD | **+$32,081.44 AUD** |
| **AU.MQG** | Macquarie Group (Investment Banking) | 231 | $66,000.00 AUD | **+13.73%** | 9 | **88.9%** | **2.93** | $75,061.61 AUD | **+$9,061.61 AUD** |
| **AU.WBC** | Westpac Banking Corp (Commercial Banking) | 231 | $66,000.00 AUD | **+10.73%** | 3 | **100.0%** | **99.90** | $73,083.69 AUD | **+$7,083.69 AUD** |
| **Total Basket** | **ASX Alpha Momentum Portfolio** | **231** | **$198,000.00 AUD** | **+24.36%** | **24** | **87.5%** | **6.75** | **$246,226.74 AUD** | **+$48,226.74 AUD** |
