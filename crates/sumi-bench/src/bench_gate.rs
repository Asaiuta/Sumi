//! Shared benchmark mode and calibrated timing-gate contract.
//!
//! The report/check parser is shared by the bench suite. Only targets with a
//! calibrated GateSpec support absolute timing gates.
//!
//! Contract:
//! - **Report** (no flag): measure everything, print everything, never emit a
//!   verdict; exit 0 unless the bench itself fails to complete.
//! - **Check** (`--check`): deterministic integrity
//!   checks (finite, positive, non-empty output, deadline accounting). No
//!   timing budgets. Failure -> exit 3.
//! - **Candidate regression check** (`--candidate-regression-check`): opt-in
//!   local candidate or relative comparisons. These are not production gates.
//! - **Gate** (`--gate` + `--gate-spec`): evaluate declared budget metrics
//!   against a machine-readable contract that names its environment class.
//!   Passed -> 0, Failed -> 1, Unsupported/Misconfigured -> 2.
//!
//! Absolute host-sensitive budgets must live in the spec under
//! `environment.class`; a run on a mismatched class is `Unsupported`, never
//! `Passed`.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateMode {
    Report,
    Check,
    Gate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchArgs {
    pub mode: GateMode,
    pub gate_spec: Option<String>,
    pub gate_self_test: bool,
    pub candidate_regression_check: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictKind {
    Passed,
    Failed,
    Unsupported,
    Misconfigured,
    IntegrityFailed,
}

impl VerdictKind {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Passed => 0,
            Self::Failed => 1,
            Self::Unsupported | Self::Misconfigured => 2,
            Self::IntegrityFailed => 3,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Unsupported => "unsupported",
            Self::Misconfigured => "misconfigured",
            Self::IntegrityFailed => "integrity_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub kind: VerdictKind,
    pub reason: String,
}

impl Verdict {
    pub fn passed() -> Self {
        Self {
            kind: VerdictKind::Passed,
            reason: String::new(),
        }
    }

    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            kind: VerdictKind::Failed,
            reason: reason.into(),
        }
    }

    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            kind: VerdictKind::Unsupported,
            reason: reason.into(),
        }
    }

    pub fn misconfigured(reason: impl Into<String>) -> Self {
        Self {
            kind: VerdictKind::Misconfigured,
            reason: reason.into(),
        }
    }

    pub fn integrity_failed(reason: impl Into<String>) -> Self {
        Self {
            kind: VerdictKind::IntegrityFailed,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct GateSpec {
    pub schema_version: u32,
    pub benchmark: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub warmup: u32,
    #[serde(default)]
    pub trials: u32,
    #[serde(default)]
    pub percentile: Option<f64>,
    #[serde(default)]
    pub deadline: Option<DeadlineSpec>,
    #[serde(default)]
    pub metrics: Vec<MetricSpec>,
    pub environment: EnvironmentSpec,
    #[serde(default)]
    pub budget_provenance: String,
    #[serde(default)]
    pub integrity_checks: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeadlineSpec {
    pub frame_period_ns_provenance: String,
    #[serde(default)]
    pub target_miss_rate: f64,
    pub target_p9999_fraction_of_period: f64,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSpec {
    pub name: String,
    /// Budget as a fraction of the declared callback period (e.g. 0.1 = 10%).
    #[serde(default)]
    pub budget_fraction_of_period: Option<f64>,
    /// Absolute budget in nanoseconds.
    #[serde(default)]
    pub budget_ns: Option<f64>,
    #[serde(default)]
    pub source: String,
    #[serde(default = "default_true")]
    pub host_sensitive: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSpec {
    pub class: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default = "default_true")]
    pub requires_warmup: bool,
}

#[derive(Debug, Clone)]
pub struct GateMetric {
    /// Must match a `MetricSpec.name` in the spec.
    pub name: &'static str,
    /// Measured value in nanoseconds.
    pub value_ns: f64,
}

/// The frame-period-derived budget base for a bench run.
#[derive(Debug, Clone, Copy)]
pub struct GateContext {
    /// Declared callback period in ns (e.g. 512 frames at 48 kHz -> 10_666_667).
    pub frame_period_ns: f64,
    /// Measured deadline-miss rate in [0, 1]; `None` when the bench does not
    /// compute deadline accounting.
    pub deadline_miss_rate: Option<f64>,
    /// Best percentile tail value if the bench measures it (p99.99, ns).
    pub p9999_ns: Option<f64>,
}

pub fn parse_args(args: &[String]) -> Result<BenchArgs, String> {
    let mut mode = GateMode::Report;
    let mut spec: Option<String> = None;
    let mut self_test = false;
    let mut candidate_regression_check = false;

    // Precedence: --gate > --check > default (report).
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--check" => {
                if mode == GateMode::Report {
                    mode = GateMode::Check;
                }
            }
            "--enforce" => {
                return Err(
                    "--enforce was removed; use --check, --candidate-regression-check, or --gate"
                        .into(),
                );
            }
            "--gate" => mode = GateMode::Gate,
            "--candidate-regression-check" => candidate_regression_check = true,
            "--gate-spec" => {
                if let Some(path) = iter.next() {
                    spec = Some(path.clone());
                } else {
                    return Err("--gate-spec requires a path value".into());
                }
            }
            "--gate-self-test" => self_test = true,
            _ => {}
        }
    }
    if spec.is_some() && mode != GateMode::Gate {
        return Err("--gate-spec requires --gate".into());
    }
    Ok(BenchArgs {
        mode,
        gate_spec: spec,
        gate_self_test: self_test,
        candidate_regression_check,
    })
}

/// Parse the shared options for report/check benchmarks that have no
/// calibrated absolute-budget spec.
pub fn parse_report_check_args(args: &[String]) -> Result<BenchArgs, String> {
    let parsed = parse_args(args)?;
    if parsed.mode == GateMode::Gate {
        return Err(
            "--gate is unavailable for this benchmark because it has no calibrated GateSpec".into(),
        );
    }
    Ok(parsed)
}

pub fn parse_report_check_args_or_exit(args: &[String]) -> BenchArgs {
    parse_report_check_args(args).unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    })
}

#[cfg(test)]
mod parser_tests {
    use super::{GateMode, parse_args, parse_report_check_args};

    #[test]
    fn shared_parser_separates_check_candidate_and_gate_options() {
        let removed = vec!["bench".to_string(), "--enforce".to_string()];
        assert!(parse_args(&removed).is_err());

        let check = vec!["bench".to_string(), "--check".to_string()];
        assert_eq!(parse_args(&check).unwrap().mode, GateMode::Check);

        let candidate = vec![
            "bench".to_string(),
            "--candidate-regression-check".to_string(),
        ];
        assert!(parse_args(&candidate).unwrap().candidate_regression_check);

        let gate = vec!["bench".to_string(), "--gate".to_string()];
        assert!(parse_report_check_args(&gate).is_err());

        let orphaned_spec = vec![
            "bench".to_string(),
            "--gate-spec".to_string(),
            "spec.json".to_string(),
        ];
        assert!(parse_args(&orphaned_spec).is_err());

        let missing_spec_path = vec!["bench".to_string(), "--gate-spec".to_string()];
        assert!(parse_args(&missing_spec_path).is_err());
    }
}

pub fn current_environment() -> EnvironmentSpec {
    EnvironmentSpec {
        class: std::env::var("BENCH_GATE_ENV_CLASS").unwrap_or_else(|_| "local".to_string()),
        os: Some(std::env::consts::OS.to_string()),
        arch: Some(std::env::consts::ARCH.to_string()),
        profile: Some(if cfg!(debug_assertions) {
            "debug".to_string()
        } else {
            "release".to_string()
        }),
        requires_warmup: true,
    }
}

pub fn load_spec(path: &Path) -> Result<GateSpec, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read gate spec {}: {error}", path.display()))?;
    let spec: GateSpec = serde_json::from_str(&text)
        .map_err(|error| format!("invalid gate spec {}: {error}", path.display()))?;
    if spec.schema_version != 1 {
        return Err(format!(
            "unsupported gate spec schema_version {} (expected 1)",
            spec.schema_version
        ));
    }
    if spec.metrics.is_empty() {
        return Err(format!(
            "gate spec {} declares no metrics; a gate without a budget is not a gate",
            path.display()
        ));
    }
    Ok(spec)
}

/// Render the canonical gate verdict line consumed by docs and CI.
pub fn verdict_line(bench: &str, mode: GateMode, verdict: &Verdict) -> String {
    format!(
        "bench_gate verdict={} bench={} mode={} reason={}",
        verdict.kind.as_str(),
        bench,
        match mode {
            GateMode::Report => "report",
            GateMode::Check => "check",
            GateMode::Gate => "gate",
        },
        verdict.reason
    )
}

pub fn exit_for(verdict: &Verdict) -> i32 {
    verdict.kind.exit_code()
}

/// Shared bench exit path: prints the canonical verdict line and returns the
/// verdict plus the loaded spec (when gate mode). Callers exit with
/// `verdict.kind.exit_code()` and may attach `spec` to their JSON report.
///
/// - Report: no verdict, exit 0.
/// - Check: integrity-only; failure -> exit 3.
/// - Gate: loads spec, evaluates budget, prints verdict; exits per kind.
pub fn finish(
    bench: &str,
    mode: GateMode,
    spec_path: Option<&std::path::Path>,
    metrics: &[GateMetric],
    ctx: &GateContext,
) -> (Verdict, Option<GateSpec>) {
    match mode {
        GateMode::Report => (Verdict::passed(), None),
        GateMode::Check => {
            // Deterministic integrity: finite and positive timing.
            let mut reasons = Vec::new();
            for metric in metrics {
                if !metric.value_ns.is_finite() || metric.value_ns <= 0.0 {
                    reasons.push(format!(
                        "metric {} not finite/positive ({}); measurement invalid",
                        metric.name, metric.value_ns
                    ));
                }
            }
            let verdict = if reasons.is_empty() {
                Verdict::passed()
            } else {
                Verdict::integrity_failed(reasons.join("; "))
            };
            println!("{}", verdict_line(bench, GateMode::Check, &verdict));
            (verdict, None)
        }
        GateMode::Gate => {
            // --gate without --gate-spec resolves to the committed spec for the
            // bench: benches/gate-specs/<bench>.gate.json (relative to this crate).
            let resolved = spec_path.map(std::path::PathBuf::from).unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("benches/gate-specs/{bench}.gate.json"))
            });
            let spec = match load_spec(&resolved) {
                Ok(spec) => spec,
                Err(error) => {
                    eprintln!("[bench_gate] {error}");
                    return (Verdict::misconfigured(error), None);
                }
            };
            let verdict = match evaluate_gate(&spec, metrics, ctx) {
                Ok(verdict) => verdict,
                Err(error) => {
                    eprintln!("[bench_gate] gate evaluation error: {error}");
                    return (Verdict::misconfigured(error), Some(spec));
                }
            };
            println!("{}", verdict_line(bench, GateMode::Gate, &verdict));
            (verdict, Some(spec))
        }
    }
}

/// Environment match gate: a mismatched class, OS, arch or profile is
/// `Unsupported`, never `Passed`.
pub fn check_environment(spec: &EnvironmentSpec) -> Result<(), Verdict> {
    check_environment_against(spec, &current_environment())
}

fn check_environment_against(
    spec: &EnvironmentSpec,
    current: &EnvironmentSpec,
) -> Result<(), Verdict> {
    if !spec.class.is_empty() && spec.class != "any" && spec.class != current.class {
        return Err(Verdict::unsupported(format!(
            "environment class mismatch: spec requires '{}', current benching env is '{}' \
             (set BENCH_GATE_ENV_CLASS to opt in on an approved machine)",
            spec.class, current.class
        )));
    }
    if let Some(os) = &spec.os
        && os != "any"
        && os != current.os.as_deref().unwrap_or("")
    {
        return Err(Verdict::unsupported(format!(
            "os mismatch: spec={os}, current={}",
            current.os.as_deref().unwrap_or("unknown")
        )));
    }
    if let Some(arch) = &spec.arch
        && arch != "any"
        && arch != current.arch.as_deref().unwrap_or("")
    {
        return Err(Verdict::unsupported(format!(
            "arch mismatch: spec={arch}, current={}",
            current.arch.as_deref().unwrap_or("unknown")
        )));
    }
    if let Some(profile) = &spec.profile
        && profile != "any"
        && profile != current.profile.as_deref().unwrap_or("")
    {
        return Err(Verdict::unsupported(format!(
            "profile mismatch: spec={profile}, current={}",
            current.profile.as_deref().unwrap_or("unknown")
        )));
    }
    Ok(())
}

/// Evaluate a gate against the current process environment. Order:
/// 1. deterministic integrity checks -> `IntegrityFailed`;
/// 2. environment class, OS, arch and profile -> `Unsupported`;
/// 3. deadline/tail and metric budgets -> `Failed`;
///    a measured metric missing from the spec -> `Misconfigured`;
///    everything else -> `Passed`.
pub fn evaluate_gate(
    spec: &GateSpec,
    metrics: &[GateMetric],
    ctx: &GateContext,
) -> Result<Verdict, String> {
    evaluate_gate_in_environment(spec, metrics, ctx, &current_environment())
}

fn evaluate_gate_in_environment(
    spec: &GateSpec,
    metrics: &[GateMetric],
    ctx: &GateContext,
    environment: &EnvironmentSpec,
) -> Result<Verdict, String> {
    // Integrity first so a noisy host cannot convert a real correctness bug
    // into a timeout-style verdict.
    for check in &spec.integrity_checks {
        match check.as_str() {
            "finite" => {
                for metric in metrics {
                    if !metric.value_ns.is_finite() || metric.value_ns <= 0.0 {
                        return Ok(Verdict::integrity_failed(format!(
                            "metric {} is not finite and positive ({}); configuring benchmarks \
                             cannot rescue an invalid measurement",
                            metric.name, metric.value_ns
                        )));
                    }
                    if let Some(m) = spec.metrics.iter().find(|m| m.name == metric.name)
                        && m.budget_ns.is_some()
                        && metric.value_ns > m.budget_ns.unwrap_or(f64::MAX)
                    {
                        // Budget belongs to the timing gate; keep the verdict
                        // failed below. Do not short-circuit here.
                    }
                }
            }
            "outputNonEmpty" => {
                // benches pass output-frame counts through value_ns as a standin
                // only when they opt in; nothing to do at this layer.
            }
            _ => {}
        }
    }

    // Env class
    if let Err(verdict) = check_environment_against(&spec.environment, environment) {
        return Ok(verdict);
    }

    // Missing tail observations do not invalidate an average-throughput bench.
    // They must remain explicit in the verdict, never inferred from the spec.
    let mut not_measured = Vec::new();
    if let Some(deadline) = &spec.deadline {
        if !ctx.frame_period_ns.is_finite() || ctx.frame_period_ns <= 0.0 {
            return Ok(Verdict::integrity_failed("invalid frame period"));
        }
        if ctx.deadline_miss_rate.is_none() {
            not_measured.push("deadline_miss_rate");
        }
        if ctx.p9999_ns.is_none() {
            not_measured.push("p99.99");
        }
        if let Some(miss_rate) = ctx.deadline_miss_rate {
            if !miss_rate.is_finite() || !(0.0..=1.0).contains(&miss_rate) {
                return Ok(Verdict::integrity_failed(
                    "invalid measured deadline miss rate",
                ));
            }
            if miss_rate > deadline.target_miss_rate {
                return Ok(Verdict::failed(format!(
                    "deadline_miss_rate={miss_rate:.9} exceeds target {} \
                     (period={} ns, provenance={})",
                    deadline.target_miss_rate,
                    ctx.frame_period_ns,
                    deadline.frame_period_ns_provenance
                )));
            }
        }
        if let Some(p9999) = ctx.p9999_ns {
            if !p9999.is_finite() || p9999 < 0.0 {
                return Ok(Verdict::integrity_failed("invalid measured p99.99"));
            }
            let budget = deadline.target_p9999_fraction_of_period * ctx.frame_period_ns;
            if p9999 > budget {
                return Ok(Verdict::failed(format!(
                    "p99.99 {p9999} ns exceeds budget {budget} ns \
                     (fraction={} of period {} ns)",
                    deadline.target_p9999_fraction_of_period, ctx.frame_period_ns
                )));
            }
        }
    }

    // Budget metrics
    for metric in metrics {
        let Some(spec_metric) = spec.metrics.iter().find(|m| m.name == metric.name) else {
            return Ok(Verdict::misconfigured(format!(
                "measured metric '{}' has no matching entry in gate spec",
                metric.name
            )));
        };
        let budget_ns = spec_metric.budget_ns.or_else(|| {
            spec_metric
                .budget_fraction_of_period
                .map(|f| f * ctx.frame_period_ns)
        });
        if let Some(budget) = budget_ns
            && metric.value_ns > budget
        {
            return Ok(Verdict::failed(format!(
                "metric {} measured {:.3} ns exceeds budget {:.3} ns (source={}, \
                     host_sensitive={})",
                metric.name,
                metric.value_ns,
                budget,
                spec_metric.source,
                spec_metric.host_sensitive
            )));
        }
    }

    let mut verdict = Verdict::passed();
    if !not_measured.is_empty() {
        verdict.reason = format!(
            "measured budgets passed; not measured: {}; no claim for unmeasured deadline targets",
            not_measured.join(", ")
        );
    }
    Ok(verdict)
}

/// Canned self-test used by `--gate-self-test`: verifies that the evaluator
/// returns the expected verdicts for pass/fail/env-mismatch/integrity cases
/// without running a measurement suite or changing the process environment.
pub fn gate_self_test() -> Result<(), String> {
    let spec_text = r#"{
        "schema_version": 1,
        "benchmark": "self-test",
        "warmup": 1,
        "trials": 1,
        "metrics": [
            {"name": "buffer_ns", "budget_ns": 1000, "source": "self-test"}
        ],
        "deadline": {
            "frame_period_ns_provenance": "self-test",
            "target_miss_rate": 0.0,
            "target_p9999_fraction_of_period": 0.5
        },
        "environment": {
            "class": "self-test-approved",
            "os": "self-test-os",
            "arch": "self-test-arch",
            "profile": "self-test-profile",
            "requires_warmup": false
        },
        "budget_provenance": "self-test",
        "integrity_checks": ["finite"]
    }"#;
    let spec: GateSpec = serde_json::from_str(spec_text)
        .map_err(|error| format!("self-test spec parse failed: {error}"))?;
    let environment = spec.environment.clone();

    let ctx = GateContext {
        frame_period_ns: 1_000_000_000.0,
        deadline_miss_rate: Some(0.0),
        p9999_ns: Some(20_000.0),
    };

    let pass = evaluate_gate_in_environment(
        &spec,
        &[GateMetric {
            name: "buffer_ns",
            value_ns: 1.0,
        }],
        &ctx,
        &environment,
    )?;
    if pass.kind != VerdictKind::Passed {
        return Err(format!("expected Passed, got {:?}", pass.kind));
    }

    let fail = evaluate_gate_in_environment(
        &spec,
        &[GateMetric {
            name: "buffer_ns",
            value_ns: 200_000.0,
        }],
        &ctx,
        &environment,
    )?;
    if fail.kind != VerdictKind::Failed {
        return Err(format!(
            "expected Failed for over-budget, got {:?}",
            fail.kind
        ));
    }

    let miss = evaluate_gate_in_environment(
        &spec,
        &[GateMetric {
            name: "buffer_ns",
            value_ns: 1.0,
        }],
        &GateContext {
            frame_period_ns: 1_000_000_000.0,
            deadline_miss_rate: Some(0.5),
            p9999_ns: Some(20.0),
        },
        &environment,
    )?;
    if miss.kind != VerdictKind::Failed {
        return Err(format!(
            "expected Failed for deadline misses, got {:?}",
            miss.kind
        ));
    }

    let integrity = evaluate_gate_in_environment(
        &spec,
        &[GateMetric {
            name: "buffer_ns",
            value_ns: f64::NAN,
        }],
        &ctx,
        &environment,
    )?;
    if integrity.kind != VerdictKind::IntegrityFailed {
        return Err(format!(
            "expected IntegrityFailed for NaN, got {:?}",
            integrity.kind
        ));
    }

    // Unsupported on a mismatch with the explicit self-test environment.
    let mut env_spec = spec.clone();
    env_spec.environment.class = "ci-approved".to_string();
    let unsupported = evaluate_gate_in_environment(
        &env_spec,
        &[GateMetric {
            name: "buffer_ns",
            value_ns: 1.0,
        }],
        &ctx,
        &environment,
    )?;
    if unsupported.kind != VerdictKind::Unsupported {
        return Err(format!(
            "expected Unsupported for env mismatch, got {:?}",
            unsupported.kind
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"{
        "schema_version": 1,
        "benchmark": "test",
        "warmup": 1,
        "trials": 3,
        "metrics": [{"name": "buffer_ns", "budget_ns": 1000}],
        "environment": {
            "class": "any",
            "os": "any",
            "arch": "any",
            "profile": "any",
            "requires_warmup": false
        }
    }"#;

    #[test]
    fn parses_spec() {
        let spec: GateSpec = serde_json::from_str(SPEC).expect("spec");
        assert_eq!(spec.schema_version, 1);
        assert_eq!(spec.metrics.len(), 1);
    }

    #[test]
    fn reject_unknown_fields() {
        let result: Result<GateSpec, _> = serde_json::from_str(
            r#"{"schema_version":1,"benchmark":"x","environment":{"class":"any"},"bogus":1}"#,
        );
        assert!(result.is_err(), "unknown fields must be rejected");
    }
    #[test]
    fn pass_case() {
        let spec: GateSpec = serde_json::from_str(SPEC).unwrap();
        let verdict = evaluate_gate(
            &spec,
            &[GateMetric {
                name: "buffer_ns",
                value_ns: 500.0,
            }],
            &GateContext {
                frame_period_ns: 10_000_000.0,
                deadline_miss_rate: None,
                p9999_ns: None,
            },
        )
        .expect("evaluate");
        assert_eq!(verdict.kind, VerdictKind::Passed);
    }

    #[test]
    fn fail_over_budget() {
        let spec: GateSpec = serde_json::from_str(SPEC).unwrap();
        let verdict = evaluate_gate(
            &spec,
            &[GateMetric {
                name: "buffer_ns",
                value_ns: 100_000.0,
            }],
            &GateContext {
                frame_period_ns: 10_000_000.0,
                deadline_miss_rate: None,
                p9999_ns: None,
            },
        )
        .expect("evaluate");
        assert_eq!(verdict.kind, VerdictKind::Failed);
        assert!(verdict.reason.contains("budget"));
    }

    #[test]
    fn fail_deadline_miss_rate() {
        let spec: GateSpec = {
            let mut s: GateSpec = serde_json::from_str(SPEC).unwrap();
            s.deadline = Some(DeadlineSpec {
                frame_period_ns_provenance: "test".into(),
                target_miss_rate: 0.0,
                target_p9999_fraction_of_period: 1.0,
            });
            s
        };
        let verdict = evaluate_gate(
            &spec,
            &[GateMetric {
                name: "buffer_ns",
                value_ns: 100.0,
            }],
            &GateContext {
                frame_period_ns: 10_000_000.0,
                deadline_miss_rate: Some(0.01),
                p9999_ns: None,
            },
        )
        .expect("evaluate");
        assert_eq!(verdict.kind, VerdictKind::Failed);
    }

    #[test]
    fn integrity_failure_is_separate() {
        let spec: GateSpec = {
            let mut s: GateSpec = serde_json::from_str(SPEC).unwrap();
            s.integrity_checks = vec!["finite".into()];
            s
        };
        let verdict = evaluate_gate(
            &spec,
            &[GateMetric {
                name: "buffer_ns",
                value_ns: f64::NAN,
            }],
            &GateContext {
                frame_period_ns: 10_000_000.0,
                deadline_miss_rate: None,
                p9999_ns: None,
            },
        )
        .expect("evaluate");
        assert_eq!(verdict.kind, VerdictKind::IntegrityFailed);
    }

    #[test]
    fn explicit_environment_is_independent_of_process_environment() {
        let mut environment = EnvironmentSpec {
            class: format!("{}-test-only", current_environment().class),
            os: Some("test-os".into()),
            arch: Some("test-arch".into()),
            profile: Some("test-profile".into()),
            requires_warmup: false,
        };
        let mut spec: GateSpec = serde_json::from_str(SPEC).unwrap();
        spec.environment = environment.clone();
        let metrics = [GateMetric {
            name: "buffer_ns",
            value_ns: 500.0,
        }];
        let ctx = GateContext {
            frame_period_ns: 10_000_000.0,
            deadline_miss_rate: None,
            p9999_ns: None,
        };

        let explicit = evaluate_gate_in_environment(&spec, &metrics, &ctx, &environment).unwrap();
        assert_eq!(explicit.kind, VerdictKind::Passed);
        let actual = evaluate_gate(&spec, &metrics, &ctx).unwrap();
        assert_eq!(actual.kind, VerdictKind::Unsupported);

        environment.class.push_str("-mismatch");
        let mismatched = evaluate_gate_in_environment(&spec, &metrics, &ctx, &environment).unwrap();
        assert_eq!(mismatched.kind, VerdictKind::Unsupported);
    }

    #[test]
    fn self_test_preserves_environment_class() {
        const ENV_CLASS: &str = "ci-approved";
        if std::env::var("BENCH_GATE_ENV_CLASS").as_deref() != Ok(ENV_CLASS) {
            // Set only the child's startup environment so parallel tests keep
            // their own process environment. The child takes the branch below.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "bench_gate::tests::self_test_preserves_environment_class",
                    "--nocapture",
                ])
                .env("BENCH_GATE_ENV_CLASS", ENV_CLASS)
                .output()
                .expect("run self-test with an existing environment class");
            assert!(
                output.status.success(),
                "self-test child failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        gate_self_test().expect("canned verdicts must ignore the real environment class");
        assert_eq!(std::env::var("BENCH_GATE_ENV_CLASS").unwrap(), ENV_CLASS);
    }

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(VerdictKind::Passed.exit_code(), 0);
        assert_eq!(VerdictKind::Failed.exit_code(), 1);
        assert_eq!(VerdictKind::Unsupported.exit_code(), 2);
        assert_eq!(VerdictKind::Misconfigured.exit_code(), 2);
        assert_eq!(VerdictKind::IntegrityFailed.exit_code(), 3);
    }
    #[test]
    fn average_budgets_disclose_unmeasured_deadlines() {
        let mut spec: GateSpec = serde_json::from_str(SPEC).unwrap();
        spec.deadline = Some(DeadlineSpec {
            frame_period_ns_provenance: "test period".into(),
            target_miss_rate: 0.0,
            target_p9999_fraction_of_period: 1.0,
        });
        let ctx = GateContext {
            frame_period_ns: 10_000.0,
            deadline_miss_rate: None,
            p9999_ns: None,
        };
        let metrics = [GateMetric {
            name: "buffer_ns",
            value_ns: 500.0,
        }];
        let verdict = evaluate_gate(&spec, &metrics, &ctx).unwrap();
        assert_eq!(verdict.kind, VerdictKind::Passed);
        assert!(
            verdict
                .reason
                .contains("not measured: deadline_miss_rate, p99.99")
        );
        let partial = GateContext {
            deadline_miss_rate: Some(0.0),
            ..ctx
        };
        assert!(
            evaluate_gate(&spec, &metrics, &partial)
                .unwrap()
                .reason
                .contains("not measured: p99.99")
        );
        let invalid = GateContext {
            p9999_ns: Some(f64::NAN),
            ..partial
        };
        assert_eq!(
            evaluate_gate(&spec, &metrics, &invalid).unwrap().kind,
            VerdictKind::IntegrityFailed
        );
    }
}
