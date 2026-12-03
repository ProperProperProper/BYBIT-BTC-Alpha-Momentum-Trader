//! AustralianSuper MemberDirect Universe, Categories & Allocation Rules
//!
//! Models and enforces the official AustralianSuper MemberDirect investment framework:
//! - Category A: Individual Shares (S&P/ASX 300)
//! - Category B: Pre-Approved Exchange Traded Funds (ETFs)
//! - Category C: Approved Listed Investment Companies (LICs)
//!
//! Allocation Limits & Regulatory Safeguards:
//! - Maximum MemberDirect Allocation: 80% of total super balance (20% floor in core pooled options)
//! - Single Individual Stock Cap: 20% of total balance at time of order
//! - Single LIC Cap: 20% of total balance
//! - Single Broad Index ETF Cap: up to 80% (50% for thematic/sector ETFs)
//! - Minimum Cash Buffer: $400 AUD retained in MemberDirect cash account
//! - Prohibitions: No micro-caps, penny stocks, short selling, leverage, options, or bear ETFs

use serde::{Deserialize, Serialize};

/// The three approved investment categories under AustralianSuper MemberDirect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemberDirectCategory {
    /// Category A: Any constituent of the S&P/ASX 300 Index.
    IndividualShareAsx300,
    /// Category B: Pre-approved Exchange Traded Funds (ETFs).
    ApprovedEtf,
    /// Category C: Approved Listed Investment Companies (LICs).
    ApprovedLic,
}

impl MemberDirectCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::IndividualShareAsx300 => "A. Individual Shares (S&P/ASX 300)",
            Self::ApprovedEtf => "B. Pre-Approved Exchange Traded Funds (ETFs)",
            Self::ApprovedLic => "C. Approved Listed Investment Companies (LICs)",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::IndividualShareAsx300 => "ASX_300",
            Self::ApprovedEtf => "ETF",
            Self::ApprovedLic => "LIC",
        }
    }

    pub fn default_max_allocation_ratio(self) -> f64 {
        match self {
            Self::IndividualShareAsx300 => MAX_SINGLE_STOCK_RATIO,
            Self::ApprovedEtf => MAX_BROAD_ETF_RATIO,
            Self::ApprovedLic => MAX_SINGLE_LIC_RATIO,
        }
    }
}

/// Official AustralianSuper MemberDirect Regulatory Allocation Constants
pub const MAX_TOTAL_MEMBER_DIRECT_RATIO: f64 = 0.80; // 80% of total super balance
pub const MIN_CORE_SUPER_RATIO: f64 = 0.20; // 20% floor in core options
pub const MAX_SINGLE_STOCK_RATIO: f64 = 0.20; // 20% single company stock limit
pub const MAX_SINGLE_LIC_RATIO: f64 = 0.20; // 20% single LIC limit
pub const MAX_BROAD_ETF_RATIO: f64 = 0.80; // 80% broad diversified ETF limit
pub const MAX_SECTOR_ETF_RATIO: f64 = 0.50; // 50% sector/thematic ETF limit
pub const MIN_CASH_BUFFER_AUD: f64 = 400.0; // $400 AUD minimum cash buffer
/// Platform membership administration fee ($150 p.a. paid yearly, NOT deducted from per-trade execution).
pub const MEMBER_DIRECT_ANNUAL_ADMIN_FEE_AUD: f64 = 150.0; // $150 p.a. paid yearly (excluded from trade PnL)
pub const MEMBER_DIRECT_MONTHLY_ADMIN_FEE_AUD: f64 = 12.50; // $12.50 / month paid yearly/arrears

/// MemberDirect portfolio allocation constants for a member with $200,000 AUD in MemberDirect:
/// Under AustralianSuper MemberDirect rules:
/// - MemberDirect is capped at 80% of total superannuation balance ($200,000 AUD in MemberDirect)
/// - The remaining 20% floor ($50,000 AUD) is held in core pooled options (e.g. Balanced / Growth)
/// - Total superannuation account balance = $200,000 / 0.80 = $250,000 AUD
/// - Single individual share / LIC cap = 20% of total super balance = $50,000 AUD ($250k × 20%)
/// - Active investable cash = $199,600 AUD (preserving $400 AUD minimum cash buffer)
pub const STARTING_MEMBER_DIRECT_AUD: f64 = 100.0;
pub const STARTING_SUPER_BALANCE_AUD: f64 = 100.0;
pub const STARTING_CORE_SUPER_AUD: f64 = 0.0;
pub const STARTING_PER_STOCK_ALLOCATION_AUD: f64 = 50_000.0; // 20% cap per individual stock or LIC ($50,000)

/// Official AustralianSuper MemberDirect Brokerage Fee Schedule
///
/// Deducted on execution directly from the MemberDirect cash account:
/// - First $12,500 (or part thereof): $10.00 flat
/// - Next $37,500 ($12,501 to $50,000): 0.08% (8 bps)
/// - Balance over $50,000: 0.04% (4 bps)
///
/// Inclusive of GST less AustralianSuper's 75% Reduced Input Tax Credit (RITC).
pub fn member_direct_brokerage(trade_value: f64) -> f64 {
    let val = trade_value.abs();
    if val <= 0.0001 {
        0.0
    } else if val <= 12_500.0 {
        10.00
    } else if val <= 50_000.0 {
        10.00 + (val - 12_500.0) * 0.0008
    } else {
        40.00 + (val - 50_000.0) * 0.0004
    }
}

/// Normalizes ticker by stripping exchange prefixes ("AU.", "AX.") and suffixes (".AX").
pub fn clean_ticker(ticker: &str) -> String {
    let t = ticker.trim().to_ascii_uppercase();
    t.trim_start_matches("AU.").trim_start_matches("AX.").trim_end_matches(".AX").to_string()
}

/// Metadata for an approved security on AustralianSuper MemberDirect.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberDirectSecurity {
    pub ticker: &'static str,
    pub name: &'static str,
    pub category: MemberDirectCategory,
    pub max_allocation_ratio: f64,
}

/// Curated registry of approved securities under AustralianSuper MemberDirect.
pub static APPROVED_UNIVERSE: &[MemberDirectSecurity] = &[
    // -------------------------------------------------------------------------
    // CATEGORY A: Individual Shares (S&P/ASX 300) - 20% Single Stock Cap
    // -------------------------------------------------------------------------
    // Healthcare & Biotech Compounders
    MemberDirectSecurity {
        ticker: "CSL",
        name: "CSL Limited",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "COH",
        name: "Cochlear Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SHL",
        name: "Sonic Healthcare Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PME",
        name: "Pro Medicus Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "RMD",
        name: "ResMed Inc",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "RHC",
        name: "Ramsay Health Care Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TLX",
        name: "Telix Pharmaceuticals Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NEU",
        name: "Neuren Pharmaceuticals Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "REG",
        name: "Regis Healthcare Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ANN",
        name: "Ansell Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CYC",
        name: "Cyclopharm Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "IDX",
        name: "Integral Diagnostics Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PNV",
        name: "PolyNovo Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MSB",
        name: "Mesoblast Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NAN",
        name: "Nanosonics Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SIG",
        name: "Sigma Healthcare Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "EBO",
        name: "EBOS Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Financial Services, Banking, Wealth & Insurance
    MemberDirectSecurity {
        ticker: "MQG",
        name: "Macquarie Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WBC",
        name: "Westpac Banking Corp",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CBA",
        name: "Commonwealth Bank of Australia",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NAB",
        name: "National Australia Bank Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ANZ",
        name: "ANZ Group Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BEN",
        name: "Bendigo & Adelaide Bank Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BOQ",
        name: "Bank of Queensland Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SUN",
        name: "Suncorp Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "QBE",
        name: "QBE Insurance Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "IAG",
        name: "Insurance Australia Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "AMP",
        name: "AMP Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PPT",
        name: "Perpetual Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MFG",
        name: "Magellan Financial Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "HUB",
        name: "HUB24 Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NWL",
        name: "Netwealth Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "JDO",
        name: "Judo Capital Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "GQG",
        name: "GQG Partners Inc",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ASX",
        name: "ASX Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CPU",
        name: "Computershare Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CGF",
        name: "Challenger Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Technology, Software & Digital Platforms
    MemberDirectSecurity {
        ticker: "XRO",
        name: "Xero Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "REA",
        name: "REA Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CAR",
        name: "CAR Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WTC",
        name: "WiseTech Global Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TNE",
        name: "Technology One Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ALU",
        name: "Altium Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NXT",
        name: "NEXTDC Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DTL",
        name: "Data#3 Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MP1",
        name: "Megaport Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TLS",
        name: "Telstra Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TPG",
        name: "TPG Telecom Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "HSN",
        name: "Hansen Technologies Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "APX",
        name: "Appen Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SDR",
        name: "SiteMinder Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CDA",
        name: "Codan Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Infrastructure, Industrial Logistics & High-Quality Real Estate
    MemberDirectSecurity {
        ticker: "GMG",
        name: "Goodman Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TCL",
        name: "Transurban Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "APA",
        name: "APA Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ALX",
        name: "Atlas Arteria",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BWP",
        name: "BWP Trust",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CHC",
        name: "Charter Hall Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SCG",
        name: "Scentre Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DXS",
        name: "Dexus",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CIP",
        name: "Centuria Industrial REIT",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "GPT",
        name: "GPT Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MGR",
        name: "Mirvac Group",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "VCX",
        name: "Vicinity Centres",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "QAN",
        name: "Qantas Airways Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SVW",
        name: "Seven Group Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BXB",
        name: "Brambles Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DOW",
        name: "Downer EDI Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ORA",
        name: "Orora Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SEK",
        name: "SEEK Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Quality Consumer Discretionary & Staples
    MemberDirectSecurity {
        ticker: "WES",
        name: "Wesfarmers Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "COL",
        name: "Coles Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WOW",
        name: "Woolworths Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "JBH",
        name: "JB Hi-Fi Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DMP",
        name: "Domino's Pizza Enterprises",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ARB",
        name: "ARB Corporation Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "LOV",
        name: "Lovisa Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PMV",
        name: "Premier Investments Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BRG",
        name: "Breville Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "GUD",
        name: "G.U.D. Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TWE",
        name: "Treasury Wine Estates Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "EDV",
        name: "Endeavour Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MTS",
        name: "Metcash Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "HVN",
        name: "Harvey Norman Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CWY",
        name: "Cleanaway Waste Management Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "TAH",
        name: "Tabcorp Holdings Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ALL",
        name: "Aristocrat Leisure Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SUL",
        name: "Super Retail Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Energy & Utilities
    MemberDirectSecurity {
        ticker: "WDS",
        name: "Woodside Energy Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "STO",
        name: "Santos Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ORG",
        name: "Origin Energy Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "AGL",
        name: "AGL Energy Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ALD",
        name: "Ampol Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WHC",
        name: "Whitehaven Coal Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "YAL",
        name: "Yancoal Australia Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // Mining, Resources & Materials (Evaluated & Culled by Quantitative Gate)
    MemberDirectSecurity {
        ticker: "BHP",
        name: "BHP Group Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "RIO",
        name: "Rio Tinto Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "FMG",
        name: "Fortescue Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MIN",
        name: "Mineral Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PLS",
        name: "Pilbara Minerals Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "NST",
        name: "Northern Star Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "EVN",
        name: "Evolution Mining Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "GOR",
        name: "Gold Road Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "RMS",
        name: "Ramelius Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DEG",
        name: "De Grey Mining Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SFR",
        name: "Sandfire Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "IGO",
        name: "IGO Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "LYC",
        name: "Lynas Rare Earths Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "S32",
        name: "South32 Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "JHX",
        name: "James Hardie Industries",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ORI",
        name: "Orica Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BSL",
        name: "BlueScope Steel Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "IPL",
        name: "Incitec Pivot Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CIA",
        name: "Champion Iron Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ILU",
        name: "Iluka Resources Ltd",
        category: MemberDirectCategory::IndividualShareAsx300,
        max_allocation_ratio: 0.20,
    },
    // -------------------------------------------------------------------------
    // CATEGORY B: Pre-Approved Exchange Traded Funds (ETFs)
    // -------------------------------------------------------------------------
    // Australian Broad Market & Factors
    MemberDirectSecurity {
        ticker: "VAS",
        name: "Vanguard Australian Shares Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "A200",
        name: "BetaShares Australia 200 ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "IOZ",
        name: "iShares Core S&P/ASX 200 ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "STW",
        name: "SPDR S&P/ASX 200 Fund",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "MVW",
        name: "VanEck Australian Equal Weight ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    // Global & US Equities
    MemberDirectSecurity {
        ticker: "IVV",
        name: "iShares S&P 500 ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "NDQ",
        name: "BetaShares NASDAQ 100 ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "VGS",
        name: "Vanguard MSCI Index International Shares ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "BGBL",
        name: "BetaShares Global Shares ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "QUAL",
        name: "VanEck MSCI International Quality ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "ETHI",
        name: "BetaShares Global Sustainability Leaders ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "MOAT",
        name: "VanEck Morningstar Wide Moat ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "VTS",
        name: "Vanguard US Total Market Shares Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "VEU",
        name: "Vanguard All-World ex-US Shares Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "IJR",
        name: "iShares S&P Small-Cap ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "IJH",
        name: "iShares S&P Mid-Cap ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    // Diversified All-In-One Funds
    MemberDirectSecurity {
        ticker: "VDHG",
        name: "Vanguard Diversified High Growth Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "DHHF",
        name: "BetaShares Diversified All Growth ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "VDGR",
        name: "Vanguard Growth Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "VDBA",
        name: "Vanguard Balanced Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    // Fixed Income, Cash & Bonds
    MemberDirectSecurity {
        ticker: "VAF",
        name: "Vanguard Australian Fixed Interest Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "IAF",
        name: "iShares Core Composite Bond ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "CRED",
        name: "BetaShares Australian Investment Grade Corporate Bond ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "SUBD",
        name: "BetaShares Australian Major Bank Subordinated Debt ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    MemberDirectSecurity {
        ticker: "AAA",
        name: "BetaShares Australian High Interest Cash ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.80,
    },
    // Sector, Thematic & Infrastructure (50% Regulatory Cap)
    MemberDirectSecurity {
        ticker: "VAP",
        name: "Vanguard Australian Property Securities Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.50,
    },
    MemberDirectSecurity {
        ticker: "VBLD",
        name: "Vanguard Global Infrastructure Securities Index ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.50,
    },
    MemberDirectSecurity {
        ticker: "QRE",
        name: "BetaShares Australian Resources Sector ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.50,
    },
    MemberDirectSecurity {
        ticker: "IXJ",
        name: "iShares Global Healthcare ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.50,
    },
    MemberDirectSecurity {
        ticker: "HACK",
        name: "BetaShares Global Cybersecurity ETF",
        category: MemberDirectCategory::ApprovedEtf,
        max_allocation_ratio: 0.50,
    },
    // -------------------------------------------------------------------------
    // CATEGORY C: Approved Listed Investment Companies (LICs) - 20% Single LIC Cap
    // -------------------------------------------------------------------------
    MemberDirectSecurity {
        ticker: "AFI",
        name: "Australian Foundation Investment Co Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "ARG",
        name: "Argo Investments Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "SOL",
        name: "Washington H. Soul Pattinson & Co Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WAM",
        name: "WAM Capital Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MIR",
        name: "Mirrabooka Investments Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "CIN",
        name: "Carlton Investments Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "BKI",
        name: "BKI Investment Company Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "MFF",
        name: "MFF Capital Investments Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "FGX",
        name: "Future Generation Investment Co Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "FGG",
        name: "Future Generation Global Co Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "DJW",
        name: "Djerriwarrh Investments Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WLE",
        name: "WAM Leaders Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WAX",
        name: "WAM Research Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "PMC",
        name: "Platinum Capital Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
    MemberDirectSecurity {
        ticker: "WAR",
        name: "WAM Strategic Value Ltd",
        category: MemberDirectCategory::ApprovedLic,
        max_allocation_ratio: 0.20,
    },
];

/// Looks up an approved security in the AustralianSuper MemberDirect universe.
pub fn lookup_member_direct(ticker: &str) -> Option<&'static MemberDirectSecurity> {
    let clean = clean_ticker(ticker);
    APPROVED_UNIVERSE.iter().find(|s| s.ticker == clean.as_str())
}

/// Checks whether a ticker is eligible under AustralianSuper MemberDirect.
pub fn is_member_direct_eligible(ticker: &str) -> bool {
    lookup_member_direct(ticker).is_some()
}

/// Returns the category of an eligible security.
pub fn category_of(ticker: &str) -> Option<MemberDirectCategory> {
    lookup_member_direct(ticker).map(|s| s.category)
}

/// Returns the maximum allowed portfolio ratio (e.g. 0.20 for single stocks, 0.80 for broad ETFs).
pub fn max_allocation_ratio_for_ticker(ticker: &str) -> f64 {
    lookup_member_direct(ticker).map(|s| s.max_allocation_ratio).unwrap_or(MAX_SINGLE_STOCK_RATIO)
}

/// Result of evaluating an order against AustralianSuper MemberDirect allocation limits.
#[derive(Debug, Clone, PartialEq)]
pub struct AllocationCheck {
    pub allowed: bool,
    pub max_permitted_order_aud: f64,
    pub proposed_holding_aud: f64,
    pub proposed_holding_pct: f64,
    pub max_allowed_pct: f64,
    pub cash_after_order_aud: f64,
    pub reason: String,
}

/// Validates whether a proposed buy order conforms to AustralianSuper MemberDirect allocation limits.
///
/// Parameters:
/// - `total_super_balance`: Total superannuation account balance (including core pooled options).
/// - `current_member_direct_cash`: Cash currently sitting in MemberDirect transaction account.
/// - `current_symbol_value`: Existing dollar value held in this specific instrument.
/// - `current_total_member_direct_holdings`: Existing sum of all positions in MemberDirect.
/// - `proposed_order_value`: Intended dollar amount of the buy order.
/// - `ticker`: Instrument symbol.
pub fn validate_member_direct_order(
    total_super_balance: f64,
    current_member_direct_cash: f64,
    current_symbol_value: f64,
    current_total_member_direct_holdings: f64,
    proposed_order_value: f64,
    ticker: &str,
) -> AllocationCheck {
    let clean = clean_ticker(ticker);
    let sec = match lookup_member_direct(&clean) {
        Some(s) => s,
        None => {
            return AllocationCheck {
                allowed: false,
                max_permitted_order_aud: 0.0,
                proposed_holding_aud: current_symbol_value,
                proposed_holding_pct: (current_symbol_value / total_super_balance) * 100.0,
                max_allowed_pct: 0.0,
                cash_after_order_aud: current_member_direct_cash,
                reason: format!(
                    "⚠️ REJECTED: Symbol '{clean}' is NOT in AustralianSuper MemberDirect approved menu (ASX 300, Approved ETFs, Approved LICs)."
                ),
            };
        }
    };

    let max_symbol_pct = sec.max_allocation_ratio;
    let max_allowed_symbol_value = total_super_balance * max_symbol_pct;
    let available_cash = (current_member_direct_cash - MIN_CASH_BUFFER_AUD).max(0.0);

    // 1. Single Holding Cap Constraint
    let remaining_symbol_room = (max_allowed_symbol_value - current_symbol_value).max(0.0);

    // 2. Total MemberDirect 80% Allocation Cap Constraint
    let max_member_direct_total = total_super_balance * MAX_TOTAL_MEMBER_DIRECT_RATIO;
    let current_total_invested = current_total_member_direct_holdings + current_member_direct_cash;
    let remaining_md_room = (max_member_direct_total - current_total_invested + current_member_direct_cash).max(0.0);

    let max_permitted_order = available_cash.min(remaining_symbol_room).min(remaining_md_room).max(0.0);

    let proposed_holding = current_symbol_value + proposed_order_value;
    let proposed_pct = (proposed_holding / total_super_balance) * 100.0;
    let cash_after = current_member_direct_cash - proposed_order_value;

    if cash_after < MIN_CASH_BUFFER_AUD {
        return AllocationCheck {
            allowed: false,
            max_permitted_order_aud: max_permitted_order,
            proposed_holding_aud: proposed_holding,
            proposed_holding_pct: proposed_pct,
            max_allowed_pct: max_symbol_pct * 100.0,
            cash_after_order_aud: cash_after,
            reason: format!(
                "⚠️ INSUFFICIENT CASH BUFFER: Order leaves ${:.2} AUD cash. Must maintain at least ${:.2} AUD cash buffer in MemberDirect.",
                cash_after, MIN_CASH_BUFFER_AUD
            ),
        };
    }

    if proposed_holding > max_allowed_symbol_value + 0.01 {
        return AllocationCheck {
            allowed: false,
            max_permitted_order_aud: max_permitted_order,
            proposed_holding_aud: proposed_holding,
            proposed_holding_pct: proposed_pct,
            max_allowed_pct: max_symbol_pct * 100.0,
            cash_after_order_aud: cash_after,
            reason: format!(
                "⚠️ EXCEEDS {:.0}% CAP for {}: Proposed holding ${:.2} AUD ({:.1}%) exceeds limit of ${:.2} AUD ({:.0}%). Max allowed order: ${:.2} AUD.",
                max_symbol_pct * 100.0,
                sec.category.label(),
                proposed_holding,
                proposed_pct,
                max_allowed_symbol_value,
                max_symbol_pct * 100.0,
                max_permitted_order
            ),
        };
    }

    AllocationCheck {
        allowed: true,
        max_permitted_order_aud: max_permitted_order,
        proposed_holding_aud: proposed_holding,
        proposed_holding_pct: proposed_pct,
        max_allowed_pct: max_symbol_pct * 100.0,
        cash_after_order_aud: cash_after,
        reason: format!(
            "✅ APPROVED: Conforms to {} allocation limits ({:.1}% <= {:.0}% cap).",
            sec.category.label(),
            proposed_pct,
            max_symbol_pct * 100.0
        ),
    }
}

/// Sizing helper for automated trading bot enforcing MemberDirect allocation limits.
pub fn calculate_bot_spend(
    total_super_balance: f64,
    current_cash: f64,
    current_symbol_value: f64,
    ticker: &str,
) -> f64 {
    let max_ratio = max_allocation_ratio_for_ticker(ticker);
    let max_symbol_cap = total_super_balance * max_ratio;
    let room = (max_symbol_cap - current_symbol_value).max(0.0);
    let available_cash = (current_cash - MIN_CASH_BUFFER_AUD).max(0.0);
    available_cash.min(room).max(0.0)
}

/// Returns all ticker symbols in the AustralianSuper MemberDirect universe.
pub fn all_member_direct_tickers() -> Vec<&'static str> {
    APPROVED_UNIVERSE.iter().map(|s| s.ticker).collect()
}

/// Returns all symbols formatted with exchange prefix ("AU.<TICKER>").
pub fn all_member_direct_symbols() -> Vec<String> {
    APPROVED_UNIVERSE.iter().map(|s| format!("AU.{}", s.ticker)).collect()
}

/// Returns symbols for a specific MemberDirect category formatted with "AU.".
pub fn member_direct_symbols_by_category(cat: MemberDirectCategory) -> Vec<String> {
    APPROVED_UNIVERSE.iter().filter(|s| s.category == cat).map(|s| format!("AU.{}", s.ticker)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lookup_and_categories() {
        assert_eq!(category_of("AU.CSL"), Some(MemberDirectCategory::IndividualShareAsx300));
        assert_eq!(category_of("VAS"), Some(MemberDirectCategory::ApprovedEtf));
        assert_eq!(category_of("AU.AFI"), Some(MemberDirectCategory::ApprovedLic));
        assert_eq!(category_of("INVALID_TICKER"), None);
    }

    #[test]
    fn test_allocation_caps() {
        assert_eq!(max_allocation_ratio_for_ticker("AU.CSL"), 0.20);
        assert_eq!(max_allocation_ratio_for_ticker("AU.MQG"), 0.20);
        assert_eq!(max_allocation_ratio_for_ticker("AU.VAS"), 0.80);
        assert_eq!(max_allocation_ratio_for_ticker("AU.AFI"), 0.20);
    }

    #[test]
    fn test_order_validation() {
        let total_super = 100_000.0;
        let md_cash = 25_000.0;

        // 1. Order within 20% cap ($15,000 <= $20,000) with sufficient cash
        let check = validate_member_direct_order(total_super, md_cash, 0.0, 0.0, 15_000.0, "AU.CSL");
        assert!(check.allowed);

        // 2. Order exceeding 20% cap ($25,000 > $20,000) with plenty of cash ($50,000)
        let check_excess = validate_member_direct_order(total_super, 50_000.0, 0.0, 0.0, 25_000.0, "AU.CSL");
        assert!(!check_excess.allowed);
        assert!(check_excess.reason.contains("EXCEEDS 20% CAP"));

        // 3. Order violating minimum cash buffer ($400)
        let check_buffer = validate_member_direct_order(total_super, 1_000.0, 0.0, 0.0, 800.0, "AU.CSL");
        assert!(!check_buffer.allowed);
        assert!(check_buffer.reason.contains("INSUFFICIENT CASH BUFFER"));
    }

    #[test]
    fn test_member_direct_brokerage_tiers() {
        // Zero or negligible
        assert_eq!(member_direct_brokerage(0.0), 0.0);

        // Tier 1: <= $12,500 ($10 flat)
        assert_eq!(member_direct_brokerage(1_000.0), 10.00);
        assert_eq!(member_direct_brokerage(12_500.0), 10.00);

        // Tier 2: $12,501 to $50,000 ($10 + 0.08% on excess)
        // $30,000 trade: $10 + ($17,500 * 0.0008 = $14) = $24.00
        assert_eq!(member_direct_brokerage(30_000.0), 24.00);
        // $50,000 trade: $10 + ($37,500 * 0.0008 = $30) = $40.00
        assert_eq!(member_direct_brokerage(50_000.0), 40.00);

        // Tier 3: > $50,000 ($40 + 0.04% on excess)
        // $60,000 trade: $40 + ($10,000 * 0.0004 = $4) = $44.00
        assert_eq!(member_direct_brokerage(60_000.0), 44.00);
        // $100,000 trade: $40 + ($50,000 * 0.0004 = $20) = $60.00
        assert_eq!(member_direct_brokerage(100_000.0), 60.00);
    }
}
