use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tr_core::Bar;

const LATENT_DIM: usize = 8;

/// Output of the native JEPA (Joint-Embedding Predictive Architecture) latent market-state model.
#[derive(Debug, Clone)]
pub struct JepaForecast {
    pub direction: &'static str,
    pub predicted_return_score: f64,
    pub regime_surprise: f64,
    pub surprise_p90: f64,
    pub confidence: f64,
}

/// Computes the first 2 DCT-II frequency coefficients (low-freq trend, high-freq chop)
/// over a slice of recent log returns.
fn dct_rhythm(log_rets: &[f64]) -> (f64, f64) {
    let n = log_rets.len();
    if n < 2 {
        return (0.0, 0.0);
    }
    let pi = std::f64::consts::PI;
    let mut c1 = 0.0;
    let mut c2 = 0.0;
    for (k, &r) in log_rets.iter().enumerate() {
        let angle = pi * (k as f64 + 0.5) / n as f64;
        c1 += r * angle.cos();
        c2 += r * (2.0 * angle).cos();
    }
    let scale = (2.0 / n as f64).sqrt();
    ((c1 * scale).tanh(), (c2 * scale).tanh())
}

/// Encodes a bar relative to `prev_close` + 10-bar DCT frequency rhythm into an 8-D latent vector.
fn encode_bar(bar: &Bar, prev_close: f64, avg_vol: f64, dct: (f64, f64)) -> [f64; LATENT_DIM] {
    let base = prev_close.max(1e-6);
    let ret = (bar.close / base).max(1e-6).ln();
    let range = (bar.high - bar.low).max(1e-6) / base;
    let body = (bar.close - bar.open) / base;
    let upper_wick = (bar.high - bar.close.max(bar.open)).max(0.0) / base;
    let lower_wick = (bar.close.min(bar.open) - bar.low).max(0.0) / base;
    let vol_ratio = if avg_vol > 0.0 { ((bar.volume / avg_vol).clamp(0.0, 5.0) / 5.0) - 0.2 } else { 0.0 };
    [ret.tanh(), range.tanh(), body.tanh(), upper_wick.tanh(), lower_wick.tanh(), vol_ratio, dct.0, dct.1]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedJepaWeights {
    weights: HashMap<String, [[f64; LATENT_DIM]; LATENT_DIM]>,
}

fn load_weights(dir: &Path, symbol: &str) -> Option<[[f64; LATENT_DIM]; LATENT_DIM]> {
    let raw = std::fs::read_to_string(dir.join("jepa_weights.json")).ok()?;
    let parsed: PersistedJepaWeights = serde_json::from_str(&raw).ok()?;
    parsed.weights.get(symbol).copied()
}

fn save_weights(dir: &Path, symbol: &str, w: &[[f64; LATENT_DIM]; LATENT_DIM]) {
    let path = dir.join("jepa_weights.json");
    let mut parsed: PersistedJepaWeights = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(PersistedJepaWeights { weights: HashMap::new() });
    parsed.weights.insert(symbol.to_string(), *w);
    let _ = std::fs::create_dir_all(dir);
    if let Ok(json) = serde_json::to_string_pretty(&parsed) {
        let _ = std::fs::write(path, json);
    }
}

/// Trains a lightweight online latent predictor $z_{t+1} \approx W z_t$ over `bars`
/// and predicts the next latent state $\hat{z}_{T+1}$ + recent regime-shift surprise.
pub fn evaluate_jepa(bars: &[Bar]) -> Option<JepaForecast> {
    evaluate_jepa_with_dir(bars, None, "")
}

/// Persistent, recursively-learning JEPA evaluator: loads prior $W$ for `symbol` from `dir/jepa_weights.json`,
/// updates online, and persists the refined weights.
pub fn evaluate_jepa_with_dir(bars: &[Bar], dir: Option<&Path>, symbol: &str) -> Option<JepaForecast> {
    if bars.len() < 6 {
        return None;
    }

    let avg_vol = bars.iter().map(|b| b.volume).sum::<f64>() / bars.len() as f64;
    let mut log_rets = Vec::with_capacity(bars.len() - 1);
    for i in 1..bars.len() {
        let prev = bars[i - 1].close.max(1e-6);
        log_rets.push((bars[i].close / prev).max(1e-6).ln());
    }
    let mut latents = Vec::with_capacity(bars.len() - 1);
    for i in 1..bars.len() {
        let end = i;
        let start = end.saturating_sub(10);
        let dct = dct_rhythm(&log_rets[start..end]);
        latents.push(encode_bar(&bars[i], bars[i - 1].close, avg_vol, dct));
    }

    // Load persisted weights if available, otherwise initialize to 0.5*I
    let mut w = dir.and_then(|d| load_weights(d, symbol)).unwrap_or_else(|| {
        let mut init = [[0.0_f64; LATENT_DIM]; LATENT_DIM];
        for (i, row) in init.iter_mut().enumerate() {
            row[i] = 0.5;
        }
        init
    });

    let lr = 0.05;
    let l2_decay = 0.0001;
    let anchor = 0.5;
    let mut last_surprise = 0.0;
    let mut surprises = Vec::with_capacity(latents.len());
    let mut pred_sum = 0.0_f64;
    let mut pred_sq_sum = 0.0_f64;
    let mut n_preds = 0usize;

    for t in 0..latents.len().saturating_sub(1) {
        let x = &latents[t];
        let y = &latents[t + 1];
        let mut sq_err = 0.0;
        for i in 0..LATENT_DIM {
            let mut s = 0.0;
            for j in 0..LATENT_DIM {
                s += w[i][j] * x[j];
            }
            if i == 0 {
                pred_sum += s;
                pred_sq_sum += s * s;
                n_preds += 1;
            }
            let err = y[i] - s;
            sq_err += err * err;
            for j in 0..LATENT_DIM {
                // Elastic anchor toward 0.5*I + L2 regularization prevents rank-1 collapse
                let target_w = if i == j { anchor } else { 0.0 };
                w[i][j] += lr * (err * x[j] - l2_decay * (w[i][j] - target_w));
                w[i][j] = w[i][j].clamp(-2.0, 2.0);
            }
        }
        last_surprise = (sq_err / LATENT_DIM as f64).sqrt();
        surprises.push(last_surprise);
    }

    surprises.sort_by(|a, b| a.total_cmp(b));
    let surprise_p90 = if surprises.is_empty() {
        0.0
    } else {
        surprises[((surprises.len() as f64 * 0.90) as usize).min(surprises.len() - 1)]
    };

    // Variance floor check (VICReg-style anti-collapse guard)
    let pred_var = if n_preds > 1 {
        let mean = pred_sum / n_preds as f64;
        (pred_sq_sum / n_preds as f64 - mean * mean).max(0.0)
    } else {
        0.0
    };
    let collapsed = pred_var < 1e-8;

    let latest = latents.last()?;
    let mut next_pred = [0.0_f64; LATENT_DIM];
    for i in 0..LATENT_DIM {
        for j in 0..LATENT_DIM {
            next_pred[i] += w[i][j] * latest[j];
        }
    }

    // Index 0 of latent space corresponds to normalized return
    let score = if collapsed { 0.0 } else { next_pred[0] };
    let direction = if collapsed {
        "NEUTRAL"
    } else if score > 0.002 {
        "BULLISH"
    } else if score < -0.002 {
        "BEARISH"
    } else {
        "NEUTRAL"
    };
    let confidence = if collapsed { 0.05 } else { (1.0 / (1.0 + last_surprise * 4.0)).clamp(0.05, 0.99) };

    if let Some(d) = dir
        && !symbol.is_empty()
    {
        save_weights(d, symbol, &w);
    }

    Some(JepaForecast {
        direction,
        predicted_return_score: score,
        regime_surprise: last_surprise,
        surprise_p90,
        confidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(ts: i64, o: f64, h: f64, l: f64, c: f64, v: f64) -> Bar {
        Bar { ts, open: o, high: h, low: l, close: c, volume: v }
    }

    #[test]
    fn jepa_produces_forecast_for_series() {
        let bars = vec![
            bar(1, 100.0, 101.0, 99.0, 100.5, 1000.0),
            bar(2, 100.5, 102.0, 100.0, 101.5, 1100.0),
            bar(3, 101.5, 103.0, 101.0, 102.5, 1200.0),
            bar(4, 102.5, 104.0, 102.0, 103.5, 1300.0),
            bar(5, 103.5, 105.0, 103.0, 104.5, 1400.0),
            bar(6, 104.5, 106.0, 104.0, 105.5, 1500.0),
        ];
        let f = evaluate_jepa(&bars).expect("expected JEPA forecast");
        assert!(f.confidence > 0.0 && f.confidence <= 1.0);
        assert!(f.regime_surprise >= 0.0);
    }

    #[test]
    fn jepa_resists_collapse_on_constant_input() {
        let flat = vec![
            bar(1, 100.0, 100.0, 100.0, 100.0, 1000.0),
            bar(2, 100.0, 100.0, 100.0, 100.0, 1000.0),
            bar(3, 100.0, 100.0, 100.0, 100.0, 1000.0),
            bar(4, 100.0, 100.0, 100.0, 100.0, 1000.0),
            bar(5, 100.0, 100.0, 100.0, 100.0, 1000.0),
            bar(6, 100.0, 100.0, 100.0, 100.0, 1000.0),
        ];
        let f = evaluate_jepa(&flat).expect("expected JEPA forecast");
        assert_eq!(f.direction, "NEUTRAL");
        assert!(f.predicted_return_score.is_finite());
    }
}
