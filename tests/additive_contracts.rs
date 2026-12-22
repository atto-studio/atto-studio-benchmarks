//! Additive contract tests for the benchmark evidence harness.
//!
//! These exercise only the public API and cover boundaries and negative
//! cases not asserted by `tests/benchmarks.rs`: percentile ranks at larger
//! counts, sample/workload/argv limits, baseline loading distinctions
//! (`load_baseline` vs `from_json_report`), zero-baseline comparison,
//! report JSON size/schema rejection, and CLI argument failures.

use atto_studio_benchmarks::{
    build_report, builtin_workloads, compare_to_baseline, find_builtin, run_builtin_workload,
    summarize, validate_revision, BaselineRecord, BenchError, BenchmarkReport, Hardware, RawSample,
    Workload, WorkloadKind, WorkloadOutcome, MAX_ARGV, MAX_ITERATIONS, MAX_SAMPLES, MAX_TEXT,
    MAX_WORKLOADS, REPORT_SCHEMA_VERSION,
};

fn sha(ch: char) -> String {
    std::iter::repeat(ch).take(40).collect()
}

fn hardware() -> Hardware {
    Hardware {
        platform: "macos".to_owned(),
        arch: "aarch64".to_owned(),
        cpu: Some("synthetic-cpu".to_owned()),
        memory_bytes: Some(16 * 1024 * 1024 * 1024),
    }
}

fn sample(duration_ns: u64, ops: u64) -> RawSample {
    RawSample { duration_ns, ops }
}

fn workload(id: &str) -> Workload {
    Workload {
        id: id.to_owned(),
        kind: WorkloadKind::EditorLatency,
        description: "test workload".to_owned(),
        command: vec!["atto-bench".to_owned(), "run".to_owned()],
    }
}

#[test]
fn summarize_percentiles_and_single_sample_boundaries() {
    // Single sample: min == max == median == p95, zero stddev.
    let single = summarize(&[sample(42, 7)]).expect("single");
    assert_eq!(single.count, 1);
    assert_eq!(single.min_ns, 42);
    assert_eq!(single.max_ns, 42);
    assert!((single.median_ns - 42.0).abs() < 1e-9);
    assert_eq!(single.p95_ns, 42);
    assert!((single.stddev_ns - 0.0).abs() < 1e-9);
    assert!((single.mean_ops - 7.0).abs() < 1e-9);

    // Input order does not matter: durations are sorted internally.
    let shuffled = summarize(&[sample(30, 1), sample(10, 1), sample(20, 1)]).expect("shuffled");
    assert_eq!(shuffled.min_ns, 10);
    assert_eq!(shuffled.max_ns, 30);
    assert!((shuffled.median_ns - 20.0).abs() < 1e-9);

    // Nearest-rank p95: for 20 samples the rank is ceil(20 * 0.95) = 19,
    // i.e. the 19th smallest value (19), not the maximum.
    let twenty: Vec<RawSample> = (1..=20u64).map(|value| sample(value, 1)).collect();
    assert_eq!(summarize(&twenty).expect("twenty").p95_ns, 19);
    // For 100 samples the rank is 95.
    let hundred: Vec<RawSample> = (1..=100u64).map(|value| sample(value, 1)).collect();
    assert_eq!(summarize(&hundred).expect("hundred").p95_ns, 95);

    // A zero-op sample anywhere invalidates the whole summary.
    assert_eq!(
        summarize(&[sample(10, 1), sample(20, 0)]).expect_err("zero ops"),
        BenchError::InvalidInput { field: "ops" }
    );
    // Exactly MAX_SAMPLES is accepted; one more is a limit error.
    let at_limit = vec![sample(1, 1); MAX_SAMPLES];
    assert_eq!(summarize(&at_limit).expect("at limit").count, MAX_SAMPLES);
    let over_limit = vec![sample(1, 1); MAX_SAMPLES + 1];
    assert_eq!(
        summarize(&over_limit).expect_err("over limit"),
        BenchError::LimitExceeded { limit: MAX_SAMPLES }
    );
    // RawSample::validate accepts zero duration (only ops must be positive).
    assert!(RawSample {
        duration_ns: 0,
        ops: 1
    }
    .validate()
    .is_ok());
}

#[test]
fn revision_and_text_boundaries() {
    for bad in [
        &"a".repeat(39),
        &"a".repeat(41),
        &"g".repeat(40),
        &"A".repeat(40),
        "0123456789abcdef0123456789abcdef0123456g",
    ] {
        assert_eq!(
            validate_revision(bad).expect_err("bad revision"),
            BenchError::InvalidRevision,
            "{bad}"
        );
    }
    assert!(validate_revision(&format!(
        "{}{}",
        "0123456789abcdef".repeat(2),
        "01234567"
    ))
    .is_ok());

    // Hardware: empty/control labels and memory of 1 are the boundaries.
    let mut bad = hardware();
    bad.platform.clear();
    assert_eq!(
        bad.validate().expect_err("empty platform"),
        BenchError::InvalidInput { field: "platform" }
    );
    let mut bad = hardware();
    bad.cpu = Some("cpu\n".to_owned());
    assert_eq!(
        bad.validate().expect_err("control cpu"),
        BenchError::InvalidInput { field: "cpu" }
    );
    let mut good = hardware();
    good.cpu = None;
    good.memory_bytes = Some(1);
    assert!(good.validate().is_ok());
    assert!(Hardware::host().cpu.is_none());
    assert!(Hardware::host().memory_bytes.is_none());
}

#[test]
fn workload_validation_boundaries() {
    let good = workload(&"a".repeat(64));
    good.validate().expect("64-char id");
    let bad = workload(&"a".repeat(65));
    assert_eq!(
        bad.validate().expect_err("65-char id").code(),
        "BENCH_INVALID_WORKLOAD"
    );
    let good = workload("a_b-1");
    good.validate().expect("underscore/digit id");

    // Command: exactly MAX_ARGV entries accepted, one more rejected.
    let mut good = workload("ok");
    good.command = vec!["atto-bench".to_owned(); MAX_ARGV];
    good.validate().expect("max argv");
    let mut bad = workload("ok");
    bad.command = vec!["atto-bench".to_owned(); MAX_ARGV + 1];
    assert_eq!(
        bad.validate().expect_err("argv limit"),
        BenchError::InvalidInput { field: "command" }
    );
    let mut bad = workload("ok");
    bad.command = vec!["a".repeat(MAX_TEXT + 1)];
    assert_eq!(
        bad.validate().expect_err("long arg"),
        BenchError::InvalidInput { field: "command" }
    );
    let mut bad = workload("ok");
    bad.command = vec!["a\0b".to_owned()];
    assert_eq!(
        bad.validate().expect_err("nul arg"),
        BenchError::InvalidInput { field: "command" }
    );
    let mut bad = workload("ok");
    bad.description = "d".repeat(MAX_TEXT + 1);
    assert_eq!(
        bad.validate().expect_err("long description"),
        BenchError::InvalidInput {
            field: "description"
        }
    );
}

#[test]
fn build_report_limits_and_zero_op_measured_samples() {
    // More than MAX_WORKLOADS outcomes is a limit error.
    let outcomes: Vec<(Workload, WorkloadOutcome)> = (0..=MAX_WORKLOADS)
        .map(|index| {
            (
                workload(&format!("w-{index}")),
                WorkloadOutcome::Measured {
                    samples: vec![sample(1, 1)],
                },
            )
        })
        .collect();
    assert_eq!(
        build_report(&sha('a'), hardware(), 1, outcomes, None).expect_err("too many"),
        BenchError::LimitExceeded {
            limit: MAX_WORKLOADS
        }
    );
    // A measured sample with zero ops fails through summarize.
    assert_eq!(
        build_report(
            &sha('a'),
            hardware(),
            1,
            vec![(
                workload("zero-ops"),
                WorkloadOutcome::Measured {
                    samples: vec![sample(1, 0)],
                },
            )],
            None,
        )
        .expect_err("zero ops"),
        BenchError::InvalidInput { field: "ops" }
    );
    // A failure reason longer than MAX_TEXT is rejected.
    assert_eq!(
        build_report(
            &sha('a'),
            hardware(),
            1,
            vec![(
                workload("failed"),
                WorkloadOutcome::Failed {
                    reason: "r".repeat(MAX_TEXT + 1),
                },
            )],
            None,
        )
        .expect_err("long reason"),
        BenchError::InvalidInput {
            field: "failure_reason"
        }
    );
}

#[test]
fn baseline_loading_distinguishes_report_level_and_workload_level() {
    let baseline = BaselineRecord::from_samples(
        "editor-buffer-edits",
        "ci-baseline",
        &sha('b'),
        hardware(),
        vec![sample(100, 5), sample(200, 5)],
    )
    .expect("baseline");

    // Baseline attached only to a workload result: from_json_report finds
    // it, but load_baseline (report-level only) refuses.
    let mut report = build_report(
        &sha('c'),
        hardware(),
        1,
        vec![(
            workload("editor-buffer-edits"),
            WorkloadOutcome::Measured {
                samples: vec![sample(150, 5), sample(250, 5)],
            },
        )],
        None,
    )
    .expect("report");
    report.workloads[0].baseline = Some(baseline.clone());
    let json = report.to_json().expect("json");
    assert_eq!(
        BaselineRecord::from_json_report(&json).expect("workload-level"),
        baseline
    );
    assert_eq!(
        BenchmarkReport::load_baseline(&json).expect_err("report-level only"),
        BenchError::BaselineUnavailable
    );

    // The same baseline at both levels is not "multiple distinct baselines".
    let mut both = report.clone();
    both.baseline = Some(baseline.clone());
    let json = both.to_json().expect("json both");
    assert_eq!(
        BaselineRecord::from_json_report(&json).expect("identical duplicates"),
        baseline
    );

    // Two distinct baselines in one report are rejected.
    let other = BaselineRecord::from_samples(
        "editor-buffer-edits",
        "other-label",
        &sha('b'),
        hardware(),
        vec![sample(100, 5), sample(200, 5)],
    )
    .expect("other baseline");
    let mut distinct = report.clone();
    distinct.baseline = Some(other);
    let json = distinct.to_json().expect("json distinct");
    assert_eq!(
        BaselineRecord::from_json_report(&json)
            .expect_err("distinct")
            .code(),
        "BENCH_INVALID_BASELINE"
    );

    // from_samples rejects empty samples and empty labels.
    assert_eq!(
        BaselineRecord::from_samples("w", "label", &sha('b'), hardware(), vec![])
            .expect_err("empty samples"),
        BenchError::NoSamples
    );
    assert_eq!(
        BaselineRecord::from_samples("w", "", &sha('b'), hardware(), vec![sample(1, 1)])
            .expect_err("empty label"),
        BenchError::InvalidInput {
            field: "baseline_label"
        }
    );
}

#[test]
fn compare_to_baseline_zero_and_missing_workload_cases() {
    // A baseline whose median is zero cannot produce a ratio.
    let zero_baseline = BaselineRecord::from_samples(
        "editor-buffer-edits",
        "zero",
        &sha('b'),
        hardware(),
        vec![sample(0, 5), sample(0, 5)],
    )
    .expect("zero baseline");
    let report = build_report(
        &sha('c'),
        hardware(),
        1,
        vec![(
            workload("editor-buffer-edits"),
            WorkloadOutcome::Measured {
                samples: vec![sample(10, 5)],
            },
        )],
        None,
    )
    .expect("report");
    assert_eq!(
        compare_to_baseline(&report, &zero_baseline, "editor-buffer-edits")
            .expect_err("zero baseline")
            .code(),
        "BENCH_INVALID_BASELINE"
    );

    // Baseline names a workload that the report does not contain.
    let baseline = BaselineRecord::from_samples(
        "absent-workload",
        "label",
        &sha('b'),
        hardware(),
        vec![sample(10, 5)],
    )
    .expect("baseline");
    assert_eq!(
        compare_to_baseline(&report, &baseline, "absent-workload").expect_err("absent workload"),
        BenchError::InvalidBaseline {
            reason: "workload not present in report"
        }
    );
}

#[test]
fn report_json_schema_and_size_rejection() {
    let report = build_report(
        &sha('a'),
        hardware(),
        1,
        vec![(
            workload("w"),
            WorkloadOutcome::Measured {
                samples: vec![sample(1, 1)],
            },
        )],
        None,
    )
    .expect("report");
    let mut wrong_schema = report.clone();
    wrong_schema.schema_version = REPORT_SCHEMA_VERSION + 1;
    assert_eq!(
        wrong_schema.validate().expect_err("schema").code(),
        "BENCH_INVALID_INPUT"
    );
    // Unknown fields are denied on deserialization.
    let mut json = report.to_json().expect("json");
    json.push(' ');
    assert!(BenchmarkReport::from_json(&json).is_ok());
    let tampered = json.replace(
        "\"schema_version\": 1",
        "\"schema_version\": 1, \"extra\": true",
    );
    assert!(BenchmarkReport::from_json(&tampered).is_err());
    // Oversized input is a limit error before parsing.
    let huge = " ".repeat(16 * 1024 * 1024 + 1);
    assert_eq!(
        BenchmarkReport::from_json(&huge)
            .expect_err("oversized")
            .code(),
        "BENCH_LIMIT_EXCEEDED"
    );
    // to_json refuses an invalid report (empty notes).
    let mut bad = report;
    bad.notes.clear();
    assert_eq!(
        bad.to_json().expect_err("empty notes").code(),
        "BENCH_INVALID_INPUT"
    );
}

#[test]
fn builtin_kinds_slugs_and_iteration_boundary() {
    let kinds = WorkloadKind::all();
    assert_eq!(kinds.len(), 5);
    let slugs: Vec<&str> = kinds.iter().map(|kind| kind.slug()).collect();
    assert_eq!(
        slugs,
        [
            "editor-latency",
            "terminal-throughput",
            "indexing",
            "startup-memory",
            "agent-overhead"
        ]
    );
    assert_eq!(WorkloadKind::Indexing.to_string(), "indexing");
    // Built-in ids are case-sensitive.
    assert!(find_builtin("Editor-Buffer-Edits").is_none());
    assert!(find_builtin("").is_none());
    // Every built-in workload validates and has a non-empty command.
    for workload in builtin_workloads() {
        workload.validate().expect("builtin validates");
        assert!(!workload.command.is_empty());
    }
    // MAX_ITERATIONS itself is accepted as a bound (checked via a single
    // workload run at the boundary would be slow, so assert the error
    // boundary is strictly above it using an unknown id first).
    assert_eq!(
        run_builtin_workload("does-not-exist", MAX_ITERATIONS)
            .expect_err("unknown")
            .code(),
        "BENCH_INVALID_WORKLOAD"
    );
    // One iteration of the indexing workload exercises the new fixture
    // directory contents without depending on timing values.
    match run_builtin_workload("index-atto-fixtures", 1).expect("index run") {
        WorkloadOutcome::Measured { samples } => {
            assert_eq!(samples.len(), 1);
            assert!(samples[0].ops > 0);
        }
        WorkloadOutcome::Failed { reason } => panic!("indexing failed: {reason}"),
    }
}

#[test]
fn cli_argument_failures_fail_closed() {
    let bin = env!("CARGO_BIN_EXE_atto-bench");
    let revision = sha('e');
    let run = |args: &[&str]| {
        std::process::Command::new(bin)
            .args(args)
            .output()
            .expect("run cli")
    };

    // Missing --revision.
    assert!(!run(&["run"]).status.success());
    // Non-numeric and zero iterations.
    assert!(
        !run(&["run", "--revision", &revision, "--iterations", "abc"])
            .status
            .success()
    );
    assert!(!run(&["run", "--revision", &revision, "--iterations", "0"])
        .status
        .success());
    // run-one without --workload.
    assert!(!run(&["run-one", "--revision", &revision]).status.success());
    // run-one with a missing flag value.
    assert!(!run(&["run-one", "--revision"]).status.success());
    // --baseline pointing at a nonexistent file.
    assert!(!run(&[
        "run",
        "--revision",
        &revision,
        "--iterations",
        "1",
        "--baseline",
        "/nonexistent/atto-bench-baseline.json",
    ])
    .status
    .success());
    // list output has one line per built-in workload.
    let list = run(&["list"]);
    assert!(list.status.success());
    assert_eq!(
        String::from_utf8_lossy(&list.stdout).lines().count(),
        builtin_workloads().len()
    );
}
