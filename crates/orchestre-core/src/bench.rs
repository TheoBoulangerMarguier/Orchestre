//! Cached public benchmark tables and a correlation benchmarker.
//!
//! The benchmarker reads existing session logs. It does not call a model.
//! A correlation is reported only with enough data points. The live baseline
//! stays on hold.

use std::fs;
use std::path::Path;

use serde::Deserialize;

pub const CACHED_TABLES: &str = include_str!("../data/benchmarks.json");

/// Starting rule: at least 30 scored traces and at least 5 distinct points.
pub const MIN_SCORED: usize = 30;
pub const MIN_DISTINCT: usize = 5;

#[derive(Debug, Clone)]
pub struct CorrelateBudget {
    pub usd: f64,
    pub max_sessions: usize,
}

impl Default for CorrelateBudget {
    fn default() -> Self {
        Self {
            usd: 0.0,
            max_sessions: 200,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TracePoint {
    pub context_tokens: u64,
    pub success: bool,
    pub usd: f64,
}

#[derive(Debug, Clone)]
pub struct CorrelateReport {
    pub scored: usize,
    pub distinct: usize,
    pub spent_usd: f64,
    pub budget_usd: f64,
    pub stopped_for_budget: bool,
    pub correlation: Option<f64>,
    pub note: String,
    pub curve: Vec<(u64, usize, usize)>,
}

#[derive(Debug, Deserialize)]
struct LogLine {
    #[serde(rename = "type")]
    kind: String,
    data: serde_json::Value,
}

pub fn cached_tables() -> &'static str {
    CACHED_TABLES
}

/// Correlate peak context tokens with success, using existing traces only.
pub fn correlate(sessions: &Path, budget: &CorrelateBudget) -> Result<CorrelateReport, String> {
    if budget.usd < 0.0 {
        return Err("benchmark budget must not be negative".into());
    }
    let mut points = Vec::new();
    let spent = 0.0;
    let mut stopped = false;
    let mut ids = session_ids(sessions)?;
    ids.sort();
    for (index, id) in ids.iter().enumerate() {
        if index >= budget.max_sessions {
            stopped = true;
            break;
        }
        let Some(point) = read_trace(&sessions.join(id))? else {
            continue;
        };
        // Existing traces are already recorded. Reading them spends nothing.
        let _ = point.usd;
        points.push(point);
    }
    let curve = curve(&points);
    let distinct = distinct_contexts(&points);
    let scored = points.len();
    let (correlation, note) = if stopped && scored < MIN_SCORED {
        (
            None,
            "stopped at the benchmarker's own session budget; no correlation".into(),
        )
    } else if scored < MIN_SCORED || distinct < MIN_DISTINCT {
        (
            None,
            format!(
                "internal curve only: {scored} scored traces and {distinct} distinct context points; a correlation needs {MIN_SCORED} traces and {MIN_DISTINCT} points"
            ),
        )
    } else {
        let xs: Vec<f64> = points.iter().map(|p| p.context_tokens as f64).collect();
        let ys: Vec<f64> = points
            .iter()
            .map(|p| if p.success { 1.0 } else { 0.0 })
            .collect();
        match spearman(&xs, &ys) {
            Some(rho) if interval_excludes_zero(rho, scored) => (
                Some(rho),
                "Spearman correlation of peak context tokens and success".into(),
            ),
            Some(_) => (
                None,
                "enough points, but the confidence interval includes zero; no correlation reported"
                    .into(),
            ),
            None => (None, "correlation was undefined for these traces".into()),
        }
    };
    Ok(CorrelateReport {
        scored,
        distinct,
        spent_usd: spent,
        budget_usd: budget.usd,
        stopped_for_budget: stopped,
        correlation,
        note,
        curve,
    })
}

impl CorrelateReport {
    pub fn render(&self) -> String {
        let mut out = format!(
            "scored={} distinct={} spent_usd={:.4} budget_usd={:.4}\n{}\n",
            self.scored, self.distinct, self.spent_usd, self.budget_usd, self.note
        );
        if let Some(rho) = self.correlation {
            out.push_str(&format!("spearman={rho:.4}\n"));
        } else {
            out.push_str("spearman=none\n");
        }
        for (bucket, pass, total) in &self.curve {
            out.push_str(&format!("context<={bucket} success={pass}/{total}\n"));
        }
        out.push_str("live baseline stays on hold; no paid API call was made\n");
        out
    }
}

fn session_ids(sessions: &Path) -> Result<Vec<String>, String> {
    if !sessions.exists() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(sessions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.path().join("events.jsonl").exists() {
            ids.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(ids)
}

fn read_trace(dir: &Path) -> Result<Option<TracePoint>, String> {
    let text = fs::read_to_string(dir.join("events.jsonl")).map_err(|e| e.to_string())?;
    let mut peak = 0;
    let mut success = None;
    let mut usd = 0.0;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_str::<LogLine>(line) else {
            continue;
        };
        if row.kind == "model_response" {
            let usage = &row.data["usage"];
            let total = usage["input"].as_u64().unwrap_or(0)
                + usage["cache_read"].as_u64().unwrap_or(0)
                + usage["cache_write_5m"].as_u64().unwrap_or(0)
                + usage["cache_write_1h"].as_u64().unwrap_or(0);
            peak = peak.max(total);
            usd += row.data["usd"].as_f64().unwrap_or(0.0);
        }
        if row.kind == "turn_ended" {
            success = Some(row.data["reason"].as_str() == Some("done"));
        }
    }
    let Some(success) = success else {
        return Ok(None);
    };
    Ok(Some(TracePoint {
        context_tokens: peak,
        success,
        usd,
    }))
}

fn curve(points: &[TracePoint]) -> Vec<(u64, usize, usize)> {
    let buckets = [16_000, 32_000, 64_000, 128_000, u64::MAX];
    let mut rows = Vec::new();
    for bucket in buckets {
        let mut pass = 0;
        let mut total = 0;
        for point in points {
            if point.context_tokens <= bucket {
                total += 1;
                if point.success {
                    pass += 1;
                }
            }
        }
        if total > 0 {
            rows.push((bucket, pass, total));
        }
    }
    rows
}

fn distinct_contexts(points: &[TracePoint]) -> usize {
    let mut values: Vec<u64> = points.iter().map(|p| p.context_tokens).collect();
    values.sort_unstable();
    values.dedup();
    values.len()
}

pub fn spearman(xs: &[f64], ys: &[f64]) -> Option<f64> {
    if xs.len() != ys.len() || xs.len() < 2 {
        return None;
    }
    pearson(&ranks(xs), &ranks(ys))
}

fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|a, b| {
        values[*a]
            .partial_cmp(&values[*b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut ranks = vec![0.0; values.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i + 1;
        while j < order.len() && values[order[j]] == values[order[i]] {
            j += 1;
        }
        let rank = (i + j - 1) as f64 / 2.0 + 1.0;
        for slot in &order[i..j] {
            ranks[*slot] = rank;
        }
        i = j;
    }
    ranks
}

fn pearson(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len() as f64;
    let mean_x = xs.iter().sum::<f64>() / n;
    let mean_y = ys.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut dx = 0.0;
    let mut dy = 0.0;
    for (x, y) in xs.iter().zip(ys) {
        num += (x - mean_x) * (y - mean_y);
        dx += (x - mean_x) * (x - mean_x);
        dy += (y - mean_y) * (y - mean_y);
    }
    if dx == 0.0 || dy == 0.0 {
        return None;
    }
    Some(num / (dx.sqrt() * dy.sqrt()))
}

fn interval_excludes_zero(rho: f64, n: usize) -> bool {
    if n <= 3 {
        return false;
    }
    let clipped = rho.clamp(-0.999_999, 0.999_999);
    let z = 0.5 * ((1.0 + clipped) / (1.0 - clipped)).ln();
    let se = 1.0 / ((n - 3) as f64).sqrt();
    let low = z - 1.96 * se;
    let high = z + 1.96 * se;
    low > 0.0 || high < 0.0
}
