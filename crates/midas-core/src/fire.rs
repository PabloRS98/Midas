//! Pure-Rust FIRE (Financial Independence, Retire Early) simulation engine
//! with deterministic SplitMix64 + Box-Muller Monte Carlo paths, Wilson 95%
//! confidence intervals, scenario comparisons, and drawdown stress testing.

use serde::{Deserialize, Serialize};

const Z_95: f64 = 1.959_963_984_540_054;

/// Input parameters for a FIRE projection and drawdown simulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FireParams {
    pub current_net_worth: f64,
    pub monthly_contribution: f64,
    pub annual_expense: f64,
    /// Expected nominal annual return in percent (e.g. `7.0`).
    pub annual_return_pct: f64,
    /// Expected annual inflation in percent (e.g. `2.5`).
    pub inflation_pct: f64,
    /// Annual portfolio fees / TER in percent (e.g. `0.2`).
    pub fee_pct: f64,
    /// Safe withdrawal rate in percent (e.g. `4.0`).
    pub swr_pct: f64,
    /// Annualized return volatility in percent (e.g. `15.0`).
    pub annual_volatility_pct: f64,
    /// Accumulation horizon in years (clamped `1..=60`).
    #[serde(default = "default_horizon_years")]
    pub horizon_years: u32,
    /// Post-FIRE withdrawal horizon in years (clamped `5..=60`).
    #[serde(default = "default_withdrawal_years")]
    pub withdrawal_years: u32,
    /// Number of Monte Carlo scenarios (clamped `50..=5000`).
    #[serde(default = "default_scenarios")]
    pub scenarios: usize,
    /// Deterministic PRNG seed.
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_horizon_years() -> u32 {
    30
}

fn default_withdrawal_years() -> u32 {
    30
}

fn default_scenarios() -> usize {
    500
}

fn default_seed() -> u64 {
    42
}

impl Default for FireParams {
    fn default() -> Self {
        Self {
            current_net_worth: 50_000.0,
            monthly_contribution: 1_000.0,
            annual_expense: 30_000.0,
            annual_return_pct: 7.0,
            inflation_pct: 2.5,
            fee_pct: 0.2,
            swr_pct: 4.0,
            annual_volatility_pct: 15.0,
            horizon_years: default_horizon_years(),
            withdrawal_years: default_withdrawal_years(),
            scenarios: default_scenarios(),
            seed: default_seed(),
        }
    }
}

/// Summary row for Conservador / Base / Optimista sensitivity comparison.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioComparison {
    pub label: String,
    pub annual_return_pct: f64,
    pub years_to_fire: Option<u32>,
    pub ending_real_p50: f64,
    pub success_rate_pct: f64,
}

/// Summary of the post-FIRE drawdown Monte Carlo simulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrawdownSummary {
    pub withdrawal_years: u32,
    pub survival_rate_pct: f64,
    pub median_ending_real: f64,
    pub max_drawdown_pct: f64,
}

/// Full output returned by [`simulate_fire`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FireSimulationResult {
    pub fire_target: f64,
    pub progress_pct: f64,
    pub real_net_return_pct: f64,
    pub years_to_fire: Option<u32>,
    pub labels: Vec<String>,
    pub nominal_series: Vec<f64>,
    pub real_series: Vec<f64>,
    pub p5: Vec<f64>,
    pub p25: Vec<f64>,
    pub p50: Vec<f64>,
    pub p75: Vec<f64>,
    pub p95: Vec<f64>,
    pub success_rate_pct: f64,
    pub wilson_low_pct: f64,
    pub wilson_high_pct: f64,
    pub scenarios_table: Vec<ScenarioComparison>,
    pub drawdown: DrawdownSummary,
}

/// Deterministic SplitMix64 PRNG with zero external dependencies.
#[derive(Debug, Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform random float in `(0, 1)`.
    fn next_open01(&mut self) -> f64 {
        let bits = self.next_u64() >> 11; // 53 bits of precision
        ((bits as f64) + 0.5) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Standard normal sample using Box-Muller transform.
    fn next_standard_normal(&mut self) -> f64 {
        let u1 = self.next_open01().max(1e-12);
        let u2 = self.next_open01();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Compute Wilson score 95% confidence interval for `successes / total`, returned as `[low_pct, high_pct]` clamped to `[0.0, 100.0]`.
pub fn wilson_95_ci(successes: usize, total: usize) -> (f64, f64) {
    if total == 0 {
        return (0.0, 0.0);
    }
    let n = total as f64;
    let p = (successes as f64) / n;
    let z2 = Z_95 * Z_95;
    let denom = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denom;
    let half = (Z_95 / denom) * ((p * (1.0 - p) / n) + (z2 / (4.0 * n * n))).max(0.0).sqrt();
    let low = ((center - half) * 100.0).clamp(0.0, 100.0);
    let high = ((center + half) * 100.0).clamp(0.0, 100.0);
    (low, high)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx = p.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let w = idx - lo as f64;
        sorted[lo] * (1.0 - w) + sorted[hi] * w
    }
}

fn real_net_annual_rate(annual_return_pct: f64, inflation_pct: f64, fee_pct: f64) -> f64 {
    let nom = annual_return_pct / 100.0;
    let infl = inflation_pct / 100.0;
    let fee = fee_pct / 100.0;
    if 1.0 + infl <= 0.0 {
        return nom - fee;
    }
    ((1.0 + nom - fee) / (1.0 + infl)) - 1.0
}

fn compute_deterministic_series(
    start: f64,
    monthly_contribution: f64,
    annual_rate: f64,
    horizon_years: u32,
) -> Vec<f64> {
    let monthly_rate = (1.0 + annual_rate).max(1e-6).powf(1.0 / 12.0) - 1.0;
    let mut series = Vec::with_capacity(horizon_years as usize + 1);
    let mut value = start;
    series.push(value);
    for _year in 1..=horizon_years {
        for _month in 0..12 {
            value = value * (1.0 + monthly_rate) + monthly_contribution;
        }
        series.push(value);
    }
    series
}

fn first_year_reaching(series: &[f64], target: f64) -> Option<u32> {
    if target <= 0.0 {
        return Some(0);
    }
    series
        .iter()
        .enumerate()
        .find(|&(_, &v)| v >= target)
        .map(|(y, _)| y as u32)
}

struct McAccumulationOutput {
    p5: Vec<f64>,
    p25: Vec<f64>,
    p50: Vec<f64>,
    p75: Vec<f64>,
    p95: Vec<f64>,
    successes: usize,
    success_rate_pct: f64,
}

#[allow(clippy::too_many_arguments)]
fn run_mc_accumulation(
    start: f64,
    monthly_contribution: f64,
    annual_real_return: f64,
    annual_vol: f64,
    horizon_years: u32,
    scenarios: usize,
    fire_target: f64,
    seed: u64,
) -> McAccumulationOutput {
    let years_len = horizon_years as usize + 1;
    let mut buckets: Vec<Vec<f64>> = (0..years_len)
        .map(|_| Vec::with_capacity(scenarios))
        .collect();

    let dt = 1.0 / 12.0;
    let mu_log = (1.0 + annual_real_return).max(1e-6).ln();
    let drift = (mu_log - 0.5 * annual_vol * annual_vol) * dt;
    let vol_step = annual_vol.max(0.0) * dt.sqrt();

    let mut rng = SplitMix64::new(seed);
    let mut successes = 0usize;

    for _ in 0..scenarios {
        let mut val = start;
        buckets[0].push(val);
        for bucket in buckets.iter_mut().take(horizon_years as usize + 1).skip(1) {
            for _ in 0..12 {
                let z = rng.next_standard_normal();
                let growth = (drift + vol_step * z).exp();
                val = (val * growth + monthly_contribution).max(0.0);
            }
            bucket.push(val);
        }
        if val >= fire_target {
            successes += 1;
        }
    }

    let mut p5 = Vec::with_capacity(years_len);
    let mut p25 = Vec::with_capacity(years_len);
    let mut p50 = Vec::with_capacity(years_len);
    let mut p75 = Vec::with_capacity(years_len);
    let mut p95 = Vec::with_capacity(years_len);

    for bucket in &mut buckets {
        bucket.sort_by(|a, b| a.total_cmp(b));
        p5.push(percentile(bucket, 0.05));
        p25.push(percentile(bucket, 0.25));
        p50.push(percentile(bucket, 0.50));
        p75.push(percentile(bucket, 0.75));
        p95.push(percentile(bucket, 0.95));
    }

    let success_rate_pct = if scenarios > 0 {
        (successes as f64 / scenarios as f64) * 100.0
    } else {
        0.0
    };

    McAccumulationOutput {
        p5,
        p25,
        p50,
        p75,
        p95,
        successes,
        success_rate_pct,
    }
}

fn run_drawdown_mc(
    initial_portfolio: f64,
    annual_expense: f64,
    annual_real_return: f64,
    annual_vol: f64,
    withdrawal_years: u32,
    scenarios: usize,
    seed: u64,
) -> DrawdownSummary {
    let dt = 1.0 / 12.0;
    let monthly_withdrawal = annual_expense.max(0.0) / 12.0;
    let mu_log = (1.0 + annual_real_return).max(1e-6).ln();
    let drift = (mu_log - 0.5 * annual_vol * annual_vol) * dt;
    let vol_step = annual_vol.max(0.0) * dt.sqrt();

    let mut rng = SplitMix64::new(seed);
    let mut survived = 0usize;
    let mut endings = Vec::with_capacity(scenarios);
    let mut max_drawdowns = Vec::with_capacity(scenarios);

    for _ in 0..scenarios {
        let mut val = initial_portfolio.max(0.0);
        let mut peak = val;
        let mut max_dd = 0.0_f64;

        for _ in 0..(withdrawal_years * 12) {
            if val <= 0.0 {
                val = 0.0;
                max_dd = 100.0;
                break;
            }
            let z = rng.next_standard_normal();
            let growth = (drift + vol_step * z).exp();
            val = val * growth - monthly_withdrawal;
            if val <= 0.0 {
                val = 0.0;
                max_dd = 100.0;
                break;
            }
            if val > peak {
                peak = val;
            }
            if peak > 0.0 {
                let dd = ((peak - val) / peak) * 100.0;
                if dd > max_dd {
                    max_dd = dd;
                }
            }
        }

        if val > 0.0 {
            survived += 1;
        }
        endings.push(val);
        max_drawdowns.push(max_dd.clamp(0.0, 100.0));
    }

    endings.sort_by(|a, b| a.total_cmp(b));
    max_drawdowns.sort_by(|a, b| a.total_cmp(b));

    let survival_rate_pct = if scenarios > 0 {
        (survived as f64 / scenarios as f64) * 100.0
    } else {
        0.0
    };

    DrawdownSummary {
        withdrawal_years,
        survival_rate_pct,
        median_ending_real: percentile(&endings, 0.50),
        max_drawdown_pct: percentile(&max_drawdowns, 0.50).clamp(0.0, 100.0),
    }
}

/// Execute a deterministic + Monte Carlo FIRE simulation.
pub fn simulate_fire(params: &FireParams) -> FireSimulationResult {
    let horizon_years = params.horizon_years.clamp(1, 60);
    let withdrawal_years = params.withdrawal_years.clamp(5, 60);
    let scenarios = params.scenarios.clamp(50, 5000);
    let annual_vol = (params.annual_volatility_pct / 100.0).max(0.0);

    let swr_ratio = (params.swr_pct / 100.0).max(1e-6);
    let fire_target = (params.annual_expense.max(0.0)) / swr_ratio;
    let progress_pct = if fire_target > 0.0 {
        (params.current_net_worth / fire_target) * 100.0
    } else {
        100.0
    };

    let nominal_net_annual = (params.annual_return_pct - params.fee_pct) / 100.0;
    let real_net_annual = real_net_annual_rate(
        params.annual_return_pct,
        params.inflation_pct,
        params.fee_pct,
    );
    let real_net_return_pct = real_net_annual * 100.0;

    let labels: Vec<String> = (0..=horizon_years)
        .map(|y| {
            if y == 0 {
                "Hoy".to_string()
            } else {
                format!("Año {y}")
            }
        })
        .collect();

    let nominal_series = compute_deterministic_series(
        params.current_net_worth,
        params.monthly_contribution,
        nominal_net_annual,
        horizon_years,
    );
    let real_series = compute_deterministic_series(
        params.current_net_worth,
        params.monthly_contribution,
        real_net_annual,
        horizon_years,
    );
    let years_to_fire = first_year_reaching(&real_series, fire_target);

    let base_mc = run_mc_accumulation(
        params.current_net_worth,
        params.monthly_contribution,
        real_net_annual,
        annual_vol,
        horizon_years,
        scenarios,
        fire_target,
        params.seed,
    );
    let (wilson_low_pct, wilson_high_pct) = wilson_95_ci(base_mc.successes, scenarios);

    let scenarios_table = [
        ("Conservador", -2.0_f64, params.seed.wrapping_add(1)),
        ("Base", 0.0_f64, params.seed),
        ("Optimista", 2.0_f64, params.seed.wrapping_add(2)),
    ]
    .into_iter()
    .map(|(label, delta, seed)| {
        let ret_pct = params.annual_return_pct + delta;
        let real_ret = real_net_annual_rate(ret_pct, params.inflation_pct, params.fee_pct);
        let det_real = compute_deterministic_series(
            params.current_net_worth,
            params.monthly_contribution,
            real_ret,
            horizon_years,
        );
        let ytf = first_year_reaching(&det_real, fire_target);
        let (ending_real_p50, success_rate_pct) = if delta == 0.0 {
            (
                base_mc.p50.last().copied().unwrap_or(0.0),
                base_mc.success_rate_pct,
            )
        } else {
            let mc = run_mc_accumulation(
                params.current_net_worth,
                params.monthly_contribution,
                real_ret,
                annual_vol,
                horizon_years,
                scenarios,
                fire_target,
                seed,
            );
            (mc.p50.last().copied().unwrap_or(0.0), mc.success_rate_pct)
        };
        ScenarioComparison {
            label: label.to_string(),
            annual_return_pct: ret_pct,
            years_to_fire: ytf,
            ending_real_p50,
            success_rate_pct,
        }
    })
    .collect();

    let drawdown = run_drawdown_mc(
        fire_target,
        params.annual_expense,
        real_net_annual,
        annual_vol,
        withdrawal_years,
        scenarios,
        params.seed.wrapping_add(0xD00D),
    );

    FireSimulationResult {
        fire_target,
        progress_pct,
        real_net_return_pct,
        years_to_fire,
        labels,
        nominal_series,
        real_series,
        p5: base_mc.p5,
        p25: base_mc.p25,
        p50: base_mc.p50,
        p75: base_mc.p75,
        p95: base_mc.p95,
        success_rate_pct: base_mc.success_rate_pct,
        wilson_low_pct,
        wilson_high_pct,
        scenarios_table,
        drawdown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_math_and_labels() {
        let params = FireParams {
            current_net_worth: 100_000.0,
            monthly_contribution: 1_000.0,
            annual_expense: 40_000.0,
            annual_return_pct: 7.0,
            inflation_pct: 2.0,
            fee_pct: 0.0,
            swr_pct: 4.0,
            annual_volatility_pct: 15.0,
            horizon_years: 25,
            withdrawal_years: 30,
            scenarios: 200,
            seed: 42,
        };
        let res = simulate_fire(&params);
        assert!((res.fire_target - 1_000_000.0).abs() < 1e-6);
        assert!((res.progress_pct - 10.0).abs() < 1e-6);
        assert_eq!(res.labels.len(), 26);
        assert_eq!(res.labels[0], "Hoy");
        assert_eq!(res.labels[25], "Año 25");
        assert_eq!(res.nominal_series.len(), 26);
        assert_eq!(res.real_series.len(), 26);
        assert!(res.nominal_series[25] > res.real_series[25]);
        assert_eq!(res.scenarios_table.len(), 3);
        assert_eq!(res.scenarios_table[0].label, "Conservador");
        assert_eq!(res.scenarios_table[1].label, "Base");
        assert_eq!(res.scenarios_table[2].label, "Optimista");
    }

    #[test]
    fn seeded_reproducibility() {
        let params = FireParams::default();
        let a = simulate_fire(&params);
        let b = simulate_fire(&params);
        assert_eq!(a.p50, b.p50);
        assert_eq!(a.success_rate_pct, b.success_rate_pct);
        assert_eq!(a.drawdown.survival_rate_pct, b.drawdown.survival_rate_pct);
        assert_eq!(a.wilson_low_pct, b.wilson_low_pct);
        assert_eq!(a.wilson_high_pct, b.wilson_high_pct);
    }

    #[test]
    fn wilson_bounds_in_range() {
        for (s, n) in [(0, 100), (50, 100), (100, 100), (0, 0), (1, 50)] {
            let (lo, hi) = wilson_95_ci(s, n);
            assert!(lo >= 0.0 && lo <= 100.0);
            assert!(hi >= 0.0 && hi <= 100.0);
            assert!(lo <= hi);
        }
    }

    #[test]
    fn percentile_ordering_every_year() {
        let res = simulate_fire(&FireParams {
            scenarios: 300,
            horizon_years: 20,
            ..FireParams::default()
        });
        for i in 0..res.labels.len() {
            assert!(res.p5[i] <= res.p25[i], "year {i}: p5 > p25");
            assert!(res.p25[i] <= res.p50[i], "year {i}: p25 > p50");
            assert!(res.p50[i] <= res.p75[i], "year {i}: p50 > p75");
            assert!(res.p75[i] <= res.p95[i], "year {i}: p75 > p95");
        }
    }

    #[test]
    fn drawdown_survival_is_reasonable() {
        let high_return = simulate_fire(&FireParams {
            annual_return_pct: 9.0,
            inflation_pct: 2.0,
            fee_pct: 0.1,
            swr_pct: 3.0,
            annual_volatility_pct: 10.0,
            scenarios: 300,
            withdrawal_years: 30,
            ..FireParams::default()
        });
        assert!(high_return.drawdown.survival_rate_pct > 95.0);
        assert!(high_return.drawdown.max_drawdown_pct >= 0.0);
        assert!(high_return.drawdown.max_drawdown_pct <= 100.0);
    }
}
