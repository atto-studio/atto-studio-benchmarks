//! Reproducible benchmark evidence harness for [Atto Studio](https://github.com/atto-studio).
//!
//! The crate records pinned revisions, hardware metadata, workload commands,
//! raw per-iteration measurements and failed runs, and computes summary
//! statistics from raw samples. It is deliberately split from the desktop IDE:
//!
//! * **No fabricated baselines** — [`BenchmarkReport::baseline`] is `None`
//!   unless a caller supplies previously recorded raw baseline measurements.
//!   [`compare_to_baseline`] refuses to compare when no baseline exists.
//! * **Raw measurements retained** — every [`RawSample`] is kept alongside the
//!   computed [`Stats`]; statistics are never invented for missing data.
//! * **Failed runs recorded** — a workload that fails or cannot execute is
//!   recorded with a stable reason and contributes no measurements.
//! * **Built-in synthetic workloads** — [`run_builtin`] executes small
//!   deterministic in-process workloads (buffer editing, line formatting,
//!   bundled `.atto` fixture indexing, JSON envelope processing and agent
//!   message accounting). They exercise the harness and produce real wall-clock
//!   timings on the host; they are synthetic micro-workloads and are *not*
//!   measurements of the desktop IDE binary.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Report schema version understood by this build.
pub const REPORT_SCHEMA_VERSION: u32 = 1;
/// Maximum workloads in one run.
pub const MAX_WORKLOADS: usize = 64;
/// Maximum measurement samples per workload.
pub const MAX_SAMPLES: usize = 100_000;
/// Maximum failed-run records per report.
pub const MAX_FAILURES: usize = 256;
/// Maximum iterations accepted by the built-in runner.
pub const MAX_ITERATIONS: u32 = 10_000;
/// Maximum command argv entries.
pub const MAX_ARGV: usize = 16;
/// Maximum bytes per argv/description field.
pub const MAX_TEXT: usize = 256;

/// Structured benchmark errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchError {
    /// Invalid caller field.
    InvalidInput {
        /// Field name.
        field: &'static str,
    },
    /// A revision was not a full 40-character lowercase git SHA.
    InvalidRevision,
    /// A workload id/name was malformed or duplicated.
    InvalidWorkload {
        /// Stable reason label.
        reason: &'static str,
    },
    /// A bounded limit was exceeded.
    LimitExceeded {
        /// Limit value.
        limit: usize,
    },
    /// No samples were available to summarize or compare.
    NoSamples,
    /// No baseline was supplied; no comparison can be fabricated.
    BaselineUnavailable,
    /// A baseline was malformed or does not match the workload or revision.
    InvalidBaseline {
        /// Stable reason label.
        reason: &'static str,
    },
}

impl BenchError {
    /// Stable machine-readable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput { .. } => "BENCH_INVALID_INPUT",
            Self::InvalidRevision => "BENCH_INVALID_REVISION",
            Self::InvalidWorkload { .. } => "BENCH_INVALID_WORKLOAD",
            Self::LimitExceeded { .. } => "BENCH_LIMIT_EXCEEDED",
            Self::NoSamples => "BENCH_NO_SAMPLES",
            Self::BaselineUnavailable => "BENCH_BASELINE_UNAVAILABLE",
            Self::InvalidBaseline { .. } => "BENCH_INVALID_BASELINE",
        }
    }
}

impl fmt::Display for BenchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { field } => write!(f, "{}: invalid field {field}", self.code()),
            Self::InvalidWorkload { reason } => write!(f, "{}: {reason}", self.code()),
            Self::LimitExceeded { limit } => write!(f, "{}: limit {limit}", self.code()),
            Self::InvalidBaseline { reason } => write!(f, "{}: {reason}", self.code()),
            Self::InvalidRevision => {
                f.write_str("BENCH_INVALID_REVISION: revision must be a full lowercase SHA")
            }
            Self::NoSamples => f.write_str("BENCH_NO_SAMPLES: no measurements recorded"),
            Self::BaselineUnavailable => {
                f.write_str("BENCH_BASELINE_UNAVAILABLE: no recorded baseline to compare against")
            }
        }
    }
}

impl std::error::Error for BenchError {}

/// Validate a full 40-character lowercase git revision.
///
/// # Errors
///
/// Returns [`BenchError::InvalidRevision`] for short SHAs, names or overlong
/// strings.
pub fn validate_revision(revision: &str) -> Result<(), BenchError> {
    if revision.len() != 40
        || !revision
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(BenchError::InvalidRevision);
    }
    Ok(())
}

fn validate_text(field: &'static str, value: &str, allow_empty: bool) -> Result<(), BenchError> {
    if (!allow_empty && value.is_empty())
        || value.len() > MAX_TEXT
        || value.chars().any(char::is_control)
    {
        return Err(BenchError::InvalidInput { field });
    }
    Ok(())
}

fn validate_command(command: &[String]) -> Result<(), BenchError> {
    if command.is_empty() || command.len() > MAX_ARGV {
        return Err(BenchError::InvalidInput { field: "command" });
    }
    for arg in command {
        if arg.len() > MAX_TEXT || arg.contains('\0') {
            return Err(BenchError::InvalidInput { field: "command" });
        }
    }
    Ok(())
}

/// Hardware metadata recorded alongside measurements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hardware {
    /// Operating system label (for example `macos`).
    pub platform: String,
    /// CPU architecture label (for example `aarch64`).
    pub arch: String,
    /// CPU model, when known.
    pub cpu: Option<String>,
    /// Physical memory in bytes, when known.
    pub memory_bytes: Option<u64>,
}

impl Hardware {
    /// Detect platform/arch on the host and leave optional details unset.
    #[must_use]
    pub fn host() -> Self {
        Self {
            platform: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            cpu: None,
            memory_bytes: None,
        }
    }

    /// Validate metadata fields.
    ///
    /// # Errors
    ///
    /// Returns validation errors for malformed labels or a zero memory size.
    pub fn validate(&self) -> Result<(), BenchError> {
        validate_text("platform", &self.platform, false)?;
        validate_text("arch", &self.arch, false)?;
        if let Some(cpu) = &self.cpu {
            validate_text("cpu", cpu, false)?;
        }
        if self.memory_bytes == Some(0) {
            return Err(BenchError::InvalidInput {
                field: "memory_bytes",
            });
        }
        Ok(())
    }
}

/// Workload categories tracked by the harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadKind {
    /// Editor buffer editing latency.
    EditorLatency,
    /// Terminal line throughput.
    TerminalThroughput,
    /// File/workspace indexing.
    Indexing,
    /// Startup and memory overhead.
    StartupMemory,
    /// Agent message/accounting overhead.
    AgentOverhead,
}

impl WorkloadKind {
    /// All built-in categories.
    #[must_use]
    pub const fn all() -> [Self; 5] {
        [
            Self::EditorLatency,
            Self::TerminalThroughput,
            Self::Indexing,
            Self::StartupMemory,
            Self::AgentOverhead,
        ]
    }

    /// Stable slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::EditorLatency => "editor-latency",
            Self::TerminalThroughput => "terminal-throughput",
            Self::Indexing => "indexing",
            Self::StartupMemory => "startup-memory",
            Self::AgentOverhead => "agent-overhead",
        }
    }
}

impl fmt::Display for WorkloadKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// One raw measurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSample {
    /// Elapsed nanoseconds for this iteration.
    pub duration_ns: u64,
    /// Logical units of work completed in this iteration.
    pub ops: u64,
}

impl RawSample {
    /// Validate sample bounds.
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::InvalidInput`] for zero ops.
    pub fn validate(&self) -> Result<(), BenchError> {
        if self.ops == 0 {
            return Err(BenchError::InvalidInput { field: "ops" });
        }
        Ok(())
    }
}

/// Summary statistics computed from raw samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    /// Number of samples.
    pub count: usize,
    /// Minimum duration.
    pub min_ns: u64,
    /// Maximum duration.
    pub max_ns: u64,
    /// Arithmetic mean duration.
    pub mean_ns: f64,
    /// Median duration (average of two middle values for even counts).
    pub median_ns: f64,
    /// 95th percentile by nearest-rank.
    pub p95_ns: u64,
    /// Population standard deviation.
    pub stddev_ns: f64,
    /// Mean total operations across samples.
    pub mean_ops: f64,
    /// Aggregate throughput in operations per second, when total time > 0.
    pub ops_per_sec: Option<f64>,
}

/// Compute summary statistics from raw samples.
///
/// # Errors
///
/// Returns [`BenchError::NoSamples`] for an empty slice or validation errors
/// for zero-operation samples.
pub fn summarize(samples: &[RawSample]) -> Result<Stats, BenchError> {
    if samples.is_empty() {
        return Err(BenchError::NoSamples);
    }
    if samples.len() > MAX_SAMPLES {
        return Err(BenchError::LimitExceeded { limit: MAX_SAMPLES });
    }
    for sample in samples {
        sample.validate()?;
    }
    let count = samples.len();
    let mut durations: Vec<u64> = samples.iter().map(|sample| sample.duration_ns).collect();
    durations.sort_unstable();
    let min_ns = durations[0];
    let max_ns = durations[count - 1];
    let sum: u128 = durations.iter().map(|&value| u128::from(value)).sum();
    let mean_ns = sum as f64 / count as f64;
    let median_ns = if count % 2 == 0 {
        let lower = durations[count / 2 - 1] as f64;
        let upper = durations[count / 2] as f64;
        (lower + upper) / 2.0
    } else {
        durations[count / 2] as f64
    };
    let p95_index = ((count as f64) * 0.95).ceil() as usize;
    let p95_ns = durations[p95_index.saturating_sub(1).min(count - 1)];
    let variance = durations
        .iter()
        .map(|&value| {
            let delta = value as f64 - mean_ns;
            delta * delta
        })
        .sum::<f64>()
        / count as f64;
    let stddev_ns = variance.sqrt();
    let total_ops: u128 = samples.iter().map(|sample| u128::from(sample.ops)).sum();
    let mean_ops = total_ops as f64 / count as f64;
    let ops_per_sec = if sum > 0 {
        Some(total_ops as f64 * 1_000_000_000.0 / sum as f64)
    } else {
        None
    };
    Ok(Stats {
        count,
        min_ns,
        max_ns,
        mean_ns,
        median_ns,
        p95_ns,
        stddev_ns,
        mean_ops,
        ops_per_sec,
    })
}

/// Recorded failed run for a workload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureRecord {
    /// Workload id.
    pub workload: String,
    /// Stable reason code/label.
    pub reason: String,
}

/// A baseline recorded previously, retained verbatim with its raw samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineRecord {
    /// Workload id the baseline belongs to.
    pub workload: String,
    /// Baseline label.
    pub label: String,
    /// Revision the baseline was measured on.
    pub revision: String,
    /// Hardware the baseline was measured on.
    pub hardware: Hardware,
    /// Raw baseline samples.
    pub samples: Vec<RawSample>,
    /// Statistics derived from the raw samples.
    pub stats: Stats,
}

impl BaselineRecord {
    /// Build a baseline from previously recorded raw samples.
    ///
    /// # Errors
    ///
    /// Returns validation errors for revision, label, hardware or samples.
    pub fn from_samples(
        workload: &str,
        label: &str,
        revision: &str,
        hardware: Hardware,
        samples: Vec<RawSample>,
    ) -> Result<Self, BenchError> {
        validate_text("workload", workload, false)?;
        validate_text("baseline_label", label, false)?;
        validate_revision(revision)?;
        hardware.validate()?;
        let stats = summarize(&samples)?;
        Ok(Self {
            workload: workload.to_owned(),
            label: label.to_owned(),
            revision: revision.to_owned(),
            hardware,
            samples,
            stats,
        })
    }

    /// Load a baseline explicitly recorded in a previously saved report JSON.
    /// The file must contain exactly one recorded baseline (either in a
    /// workload result or at the report level); none is ever synthesized.
    ///
    /// # Errors
    ///
    /// Returns parse, validation or [`BenchError::BaselineUnavailable`] when
    /// the file contains no recorded baseline.
    pub fn from_json_report(text: &str) -> Result<Self, BenchError> {
        let report = BenchmarkReport::from_json(text)?;
        let mut found: Vec<Self> = report
            .workloads
            .iter()
            .filter_map(|result| result.baseline.clone())
            .collect();
        if let Some(baseline) = report.baseline {
            found.push(baseline);
        }
        if found.is_empty() {
            return Err(BenchError::BaselineUnavailable);
        }
        if found.len() > 1 {
            let first = found.remove(0);
            if found.iter().any(|other| other != &first) {
                return Err(BenchError::InvalidBaseline {
                    reason: "report contains multiple distinct baselines",
                });
            }
        }
        let baseline = found.remove(0);
        baseline.validate()?;
        Ok(baseline)
    }

    /// Validate a deserialized baseline.
    ///
    /// # Errors
    ///
    /// Returns validation errors.
    pub fn validate(&self) -> Result<(), BenchError> {
        validate_text("workload", &self.workload, false)?;
        validate_text("baseline_label", &self.label, false)?;
        validate_revision(&self.revision)?;
        self.hardware.validate()?;
        let computed = summarize(&self.samples)?;
        if !stats_equal(&computed, &self.stats) {
            return Err(BenchError::InvalidBaseline {
                reason: "baseline stats do not match its raw samples",
            });
        }
        Ok(())
    }
}

fn stats_equal(left: &Stats, right: &Stats) -> bool {
    left.count == right.count
        && left.min_ns == right.min_ns
        && left.max_ns == right.max_ns
        && left.p95_ns == right.p95_ns
        && (left.mean_ns - right.mean_ns).abs() <= 1e-9
        && (left.median_ns - right.median_ns).abs() <= 1e-9
        && (left.stddev_ns - right.stddev_ns).abs() <= 1e-9
        && (left.mean_ops - right.mean_ops).abs() <= 1e-9
}

/// A single workload definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    /// Unique workload id.
    pub id: String,
    /// Workload category.
    pub kind: WorkloadKind,
    /// Human description.
    pub description: String,
    /// Argv command that produces this workload's measurements.
    pub command: Vec<String>,
}

impl Workload {
    /// Validate fields and identifier syntax.
    ///
    /// # Errors
    ///
    /// Returns validation errors.
    pub fn validate(&self) -> Result<(), BenchError> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            return Err(BenchError::InvalidWorkload {
                reason: "invalid workload id",
            });
        }
        validate_text("description", &self.description, false)?;
        validate_command(&self.command)
    }
}

/// Recorded measurements for one workload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkloadResult {
    /// Workload definition.
    pub workload: Workload,
    /// Raw samples retained for reproducibility.
    pub samples: Vec<RawSample>,
    /// Stats computed from samples, or `null` when no samples exist.
    pub stats: Option<Stats>,
    /// Failed attempts recorded for this workload.
    pub failures: Vec<FailureRecord>,
    /// Baseline for this workload, if previously recorded.
    pub baseline: Option<BaselineRecord>,
}

/// One workload outcome to be assembled into a report.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkloadOutcome {
    /// Measurements were captured.
    Measured {
        /// Raw samples.
        samples: Vec<RawSample>,
    },
    /// The workload could not be executed.
    Failed {
        /// Stable reason.
        reason: String,
    },
}

/// Complete benchmark report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkReport {
    /// Schema version (must be 1).
    pub schema_version: u32,
    /// Full SHA of the revision measured.
    pub revision: String,
    /// Hardware metadata.
    pub hardware: Hardware,
    /// Caller-supplied timestamp in milliseconds.
    pub generated_at_ms: u64,
    /// Per-workload results.
    pub workloads: Vec<WorkloadResult>,
    /// Report-level failed runs (including failures not tied to a workload).
    pub failed_runs: Vec<FailureRecord>,
    /// Recorded baseline for the report, if any. Never fabricated.
    pub baseline: Option<BaselineRecord>,
    /// Honest notes about methodology and scope.
    pub notes: String,
}

/// Comparison between a measured workload and its recorded baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineComparison {
    /// Workload id.
    pub workload: String,
    /// Baseline label.
    pub baseline_label: String,
    /// Median ratio `current / baseline` (below 1.0 is faster).
    pub median_ratio: f64,
    /// Mean ratio `current / baseline`.
    pub mean_ratio: f64,
    /// Whether hardware metadata matched exactly.
    pub hardware_match: bool,
    /// Whether the revision matched exactly.
    pub revision_match: bool,
}

impl BenchmarkReport {
    /// Validate report schema, revision, hardware and per-workload bounds.
    ///
    /// # Errors
    ///
    /// Returns validation errors.
    pub fn validate(&self) -> Result<(), BenchError> {
        if self.schema_version != REPORT_SCHEMA_VERSION {
            return Err(BenchError::InvalidInput {
                field: "schema_version",
            });
        }
        validate_revision(&self.revision)?;
        self.hardware.validate()?;
        validate_text("notes", &self.notes, false)?;
        if self.workloads.len() > MAX_WORKLOADS {
            return Err(BenchError::LimitExceeded {
                limit: MAX_WORKLOADS,
            });
        }
        if self.failed_runs.len() > MAX_FAILURES {
            return Err(BenchError::LimitExceeded {
                limit: MAX_FAILURES,
            });
        }
        let mut seen = BTreeSet::new();
        for result in &self.workloads {
            result.workload.validate()?;
            if !seen.insert(result.workload.id.as_str()) {
                return Err(BenchError::InvalidWorkload {
                    reason: "duplicate workload id",
                });
            }
            if result.samples.len() > MAX_SAMPLES {
                return Err(BenchError::LimitExceeded { limit: MAX_SAMPLES });
            }
            if result.failures.len() > MAX_FAILURES {
                return Err(BenchError::LimitExceeded {
                    limit: MAX_FAILURES,
                });
            }
            for failure in &result.failures {
                validate_text("failure_reason", &failure.reason, false)?;
            }
            match &result.stats {
                Some(stats) => {
                    let computed = summarize(&result.samples)?;
                    if !stats_equal(&computed, stats) {
                        return Err(BenchError::InvalidInput { field: "stats" });
                    }
                }
                None => {
                    if !result.samples.is_empty() {
                        return Err(BenchError::InvalidInput { field: "stats" });
                    }
                }
            }
            if let Some(baseline) = &result.baseline {
                baseline.validate()?;
                if baseline.workload != result.workload.id {
                    return Err(BenchError::InvalidBaseline {
                        reason: "baseline workload does not match result workload",
                    });
                }
            }
        }
        if let Some(baseline) = &self.baseline {
            baseline.validate()?;
        }
        Ok(())
    }

    /// Serialize to pretty JSON.
    ///
    /// # Errors
    ///
    /// Returns validation or serialization errors.
    pub fn to_json(&self) -> Result<String, BenchError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|_| BenchError::InvalidInput {
            field: "serialization",
        })
    }

    /// Parse and validate report JSON.
    ///
    /// # Errors
    ///
    /// Returns parse or validation errors.
    pub fn from_json(text: &str) -> Result<Self, BenchError> {
        if text.len() > 16 * 1024 * 1024 {
            return Err(BenchError::LimitExceeded {
                limit: 16 * 1024 * 1024,
            });
        }
        let report: Self =
            serde_json::from_str(text).map_err(|_| BenchError::InvalidInput { field: "json" })?;
        report.validate()?;
        Ok(report)
    }

    /// Load a previously recorded baseline report from JSON. The baseline of
    /// the loaded report must be explicitly present in the file's own
    /// `baseline` field or in a workload's baseline; nothing is synthesized.
    ///
    /// # Errors
    ///
    /// Returns parse or validation errors.
    pub fn load_baseline(text: &str) -> Result<BaselineRecord, BenchError> {
        let report = Self::from_json(text)?;
        if let Some(baseline) = report.baseline {
            return Ok(baseline);
        }
        Err(BenchError::BaselineUnavailable)
    }
}

/// Build a report from workload outcomes.
///
/// # Errors
///
/// Returns validation errors; no baseline is ever fabricated.
pub fn build_report(
    revision: &str,
    hardware: Hardware,
    generated_at_ms: u64,
    outcomes: Vec<(Workload, WorkloadOutcome)>,
    baseline: Option<BaselineRecord>,
) -> Result<BenchmarkReport, BenchError> {
    validate_revision(revision)?;
    hardware.validate()?;
    if outcomes.len() > MAX_WORKLOADS {
        return Err(BenchError::LimitExceeded {
            limit: MAX_WORKLOADS,
        });
    }
    let mut workloads = Vec::with_capacity(outcomes.len());
    let mut failed_runs = Vec::new();
    for (workload, outcome) in outcomes {
        workload.validate()?;
        match outcome {
            WorkloadOutcome::Measured { samples } => {
                let stats = if samples.is_empty() {
                    None
                } else {
                    Some(summarize(&samples)?)
                };
                workloads.push(WorkloadResult {
                    workload,
                    samples,
                    stats,
                    failures: Vec::new(),
                    baseline: None,
                });
            }
            WorkloadOutcome::Failed { reason } => {
                validate_text("failure_reason", &reason, false)?;
                let failure = FailureRecord {
                    workload: workload.id.clone(),
                    reason,
                };
                failed_runs.push(failure.clone());
                workloads.push(WorkloadResult {
                    workload,
                    samples: Vec::new(),
                    stats: None,
                    failures: vec![failure],
                    baseline: None,
                });
            }
        }
    }
    let report = BenchmarkReport {
        schema_version: REPORT_SCHEMA_VERSION,
        revision: revision.to_owned(),
        hardware,
        generated_at_ms,
        workloads,
        failed_runs,
        baseline,
        notes: "Synthetic or caller-supplied measurements recorded verbatim with raw samples. \
            No baseline numbers are fabricated; baseline is null unless previously recorded."
            .to_owned(),
    };
    report.validate()?;
    Ok(report)
}

/// Compare measured workloads against an explicitly supplied baseline.
///
/// # Errors
///
/// Returns [`BenchError::BaselineUnavailable`] if no baseline exists, or
/// [`BenchError::InvalidBaseline`] when workload ids do not match.
pub fn compare_to_baseline(
    report: &BenchmarkReport,
    baseline: &BaselineRecord,
    workload_id: &str,
) -> Result<BaselineComparison, BenchError> {
    baseline.validate()?;
    if baseline.workload != workload_id {
        return Err(BenchError::InvalidBaseline {
            reason: "baseline belongs to a different workload",
        });
    }
    let result = report
        .workloads
        .iter()
        .find(|result| result.workload.id == workload_id)
        .ok_or(BenchError::InvalidBaseline {
            reason: "workload not present in report",
        })?;
    let stats = result.stats.as_ref().ok_or(BenchError::NoSamples)?;
    if baseline.samples.is_empty() {
        return Err(BenchError::BaselineUnavailable);
    }
    let ratio = |current: f64, base: f64| -> Result<f64, BenchError> {
        if base == 0.0 {
            return Err(BenchError::InvalidBaseline {
                reason: "baseline statistic is zero",
            });
        }
        Ok(current / base)
    };
    Ok(BaselineComparison {
        workload: workload_id.to_owned(),
        baseline_label: baseline.label.clone(),
        median_ratio: ratio(stats.median_ns, baseline.stats.median_ns)?,
        mean_ratio: ratio(stats.mean_ns, baseline.stats.mean_ns)?,
        hardware_match: report.hardware == baseline.hardware,
        revision_match: report.revision == baseline.revision,
    })
}

/// Built-in synthetic workload descriptors.
#[must_use]
pub fn builtin_workloads() -> Vec<Workload> {
    let command = |name: &str| {
        vec![
            "atto-bench".to_owned(),
            "run".to_owned(),
            "--workload".to_owned(),
            name.to_owned(),
        ]
    };
    vec![
        Workload {
            id: "editor-buffer-edits".to_owned(),
            kind: WorkloadKind::EditorLatency,
            description: "Apply and undo synthetic text edits in an in-memory buffer".to_owned(),
            command: command("editor-buffer-edits"),
        },
        Workload {
            id: "terminal-line-format".to_owned(),
            kind: WorkloadKind::TerminalThroughput,
            description: "Format synthetic terminal output lines".to_owned(),
            command: command("terminal-line-format"),
        },
        Workload {
            id: "index-atto-fixtures".to_owned(),
            kind: WorkloadKind::Indexing,
            description: "Read and count lines, bytes and functions in bundled .atto fixtures"
                .to_owned(),
            command: command("index-atto-fixtures"),
        },
        Workload {
            id: "startup-json-envelope".to_owned(),
            kind: WorkloadKind::StartupMemory,
            description: "Parse and validate synthetic protocol envelopes".to_owned(),
            command: command("startup-json-envelope"),
        },
        Workload {
            id: "agent-message-pipeline".to_owned(),
            kind: WorkloadKind::AgentOverhead,
            description: "Encode and decode synthetic agent message batches".to_owned(),
            command: command("agent-message-pipeline"),
        },
    ]
}

/// Run one built-in synthetic workload for `iterations` measured iterations
/// plus a short warm-up, returning raw samples or a recorded failure reason.
///
/// # Errors
///
/// Returns validation errors for unknown workload ids or iteration bounds.
pub fn run_builtin_workload(
    workload_id: &str,
    iterations: u32,
) -> Result<WorkloadOutcome, BenchError> {
    if iterations == 0 {
        return Err(BenchError::InvalidInput {
            field: "iterations",
        });
    }
    if iterations > MAX_ITERATIONS {
        return Err(BenchError::LimitExceeded {
            limit: MAX_ITERATIONS as usize,
        });
    }
    let workload = builtin_workloads()
        .into_iter()
        .find(|workload| workload.id == workload_id)
        .ok_or(BenchError::InvalidWorkload {
            reason: "unknown built-in workload id",
        })?;
    let mut samples = Vec::with_capacity(iterations as usize);
    // Warm up once without recording.
    let _ = run_once(workload.kind);
    for _ in 0..iterations {
        let start = Instant::now();
        let outcome = run_once(workload.kind);
        let duration_ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        match outcome {
            Ok(ops) if ops > 0 => samples.push(RawSample { duration_ns, ops }),
            Ok(_) => {
                return Ok(WorkloadOutcome::Failed {
                    reason: "workload reported zero ops".to_owned(),
                })
            }
            Err(reason) => return Ok(WorkloadOutcome::Failed { reason }),
        }
    }
    Ok(WorkloadOutcome::Measured { samples })
}

fn run_once(kind: WorkloadKind) -> Result<u64, String> {
    match kind {
        WorkloadKind::EditorLatency => {
            let mut buffer = String::from("atto studio synthetic editor buffer\n");
            let mut ops = 0u64;
            for index in 0..200u32 {
                buffer.push_str(&format!(
                    "line {index}: fnc main(): int {{ return {index}; }}\n"
                ));
                ops += 1;
                if buffer.len() > 8192 {
                    buffer.truncate(4096);
                }
            }
            Ok(ops + u64::try_from(buffer.len()).unwrap_or(0))
        }
        WorkloadKind::TerminalThroughput => {
            let mut lines = Vec::new();
            for index in 0..400u32 {
                lines.push(format!("session-{index}: tick={} status=ready", index * 7));
            }
            Ok(u64::try_from(lines.len()).unwrap_or(0))
        }
        WorkloadKind::Indexing => {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join("atto");
            let entries =
                std::fs::read_dir(&root).map_err(|_| "fixture directory unreadable".to_owned())?;
            let mut files = 0u64;
            let mut lines = 0u64;
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !name.ends_with(".atto") {
                    continue;
                }
                let text = std::fs::read_to_string(entry.path())
                    .map_err(|_| "fixture file unreadable".to_owned())?;
                files += 1;
                lines += text.lines().count() as u64;
            }
            if files == 0 {
                return Err("no atto fixtures found".to_owned());
            }
            Ok(files * 100 + lines)
        }
        WorkloadKind::StartupMemory => {
            let mut total = 0u64;
            for index in 0..300u32 {
                let envelope = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": index,
                    "method": "session/ping",
                    "params": {"seq": index},
                });
                let encoded =
                    serde_json::to_string(&envelope).map_err(|_| "encode failure".to_owned())?;
                let decoded: serde_json::Value =
                    serde_json::from_str(&encoded).map_err(|_| "decode failure".to_owned())?;
                if decoded.get("method").and_then(serde_json::Value::as_str) == Some("session/ping")
                {
                    total += 1;
                }
            }
            Ok(total)
        }
        WorkloadKind::AgentOverhead => {
            let mut total = 0u64;
            for index in 0..250u32 {
                let message = serde_json::json!({
                    "role": if index % 2 == 0 { "agent" } else { "user" },
                    "content": "synthetic agent message payload",
                    "seq": index,
                });
                let encoded =
                    serde_json::to_vec(&message).map_err(|_| "encode failure".to_owned())?;
                let decoded: serde_json::Value =
                    serde_json::from_slice(&encoded).map_err(|_| "decode failure".to_owned())?;
                if decoded.get("seq").and_then(serde_json::Value::as_u64) == Some(u64::from(index))
                {
                    total += 1;
                }
            }
            Ok(total)
        }
    }
}

/// Run all built-in workloads and build a fresh report with `baseline: None`.
///
/// # Errors
///
/// Returns validation errors or I/O errors from built-in workloads. A workload
/// failure is recorded in the report rather than aborting the whole run, unless
/// the workload could not be started at all.
pub fn run_all_builtin(
    revision: &str,
    hardware: Hardware,
    iterations: u32,
    generated_at_ms: u64,
) -> Result<BenchmarkReport, BenchError> {
    let mut outcomes = Vec::new();
    for workload in builtin_workloads() {
        let outcome = run_builtin_workload(&workload.id, iterations)?;
        outcomes.push((workload, outcome));
    }
    build_report(revision, hardware, generated_at_ms, outcomes, None)
}

/// Look up a built-in workload definition by id.
#[must_use]
pub fn find_builtin(id: &str) -> Option<Workload> {
    builtin_workloads()
        .into_iter()
        .find(|workload| workload.id == id)
}
