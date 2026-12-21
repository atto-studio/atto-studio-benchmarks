//! Integration tests for benchmark evidence, statistics, failed runs,
//! baseline honesty and the CLI.

use atto_studio_benchmarks::{
    build_report, builtin_workloads, compare_to_baseline, find_builtin, run_all_builtin,
    run_builtin_workload, summarize, validate_revision, BaselineRecord, BenchError,
    BenchmarkReport, Hardware, RawSample, Workload, WorkloadKind, WorkloadOutcome, MAX_ITERATIONS,
    REPORT_SCHEMA_VERSION,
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
fn revisions_and_workload_ids_are_validated() {
    validate_revision(&sha('a')).expect("valid");
    for bad in [
        "",
        "main",
        &sha('a')[..7],
        &sha('A'),
        &format!("{}f", sha('a')),
    ] {
        assert_eq!(
            validate_revision(bad).expect_err("bad"),
            BenchError::InvalidRevision
        );
    }
    let good = workload("editor-buffer-edits");
    good.validate().expect("valid workload");
    for bad_id in ["", "Upper", "a b", "a/b", &"a".repeat(65)] {
        let mut bad = good.clone();
        bad.id = bad_id.to_owned();
        assert_eq!(
            bad.validate().expect_err("id").code(),
            "BENCH_INVALID_WORKLOAD",
            "{bad_id}"
        );
    }
    let mut bad = good.clone();
    bad.command.clear();
    assert_eq!(
        bad.validate().expect_err("command"),
        BenchError::InvalidInput { field: "command" }
    );
    let mut bad = good.clone();
    bad.description = String::new();
    assert_eq!(
        bad.validate().expect_err("description"),
        BenchError::InvalidInput {
            field: "description"
        }
    );
    let mut bad = hardware();
    bad.memory_bytes = Some(0);
    assert_eq!(
        bad.validate().expect_err("memory"),
        BenchError::InvalidInput {
            field: "memory_bytes"
        }
    );
    assert_eq!(Hardware::host().platform, std::env::consts::OS);
}

#[test]
fn statistics_are_derived_only_from_raw_samples() {
    let samples = vec![
        sample(100, 10),
        sample(300, 10),
        sample(200, 30),
        sample(400, 10),
    ];
    let stats = summarize(&samples).expect("stats");
    assert_eq!(stats.count, 4);
    assert_eq!(stats.min_ns, 100);
    assert_eq!(stats.max_ns, 400);
    assert!((stats.mean_ns - 250.0).abs() < 1e-9);
    assert!((stats.median_ns - 250.0).abs() < 1e-9);
    assert_eq!(stats.p95_ns, 400);
    // Population stddev of [100,300,200,400] around 250.
    let expected =
        (((150.0f64).powi(2) + (50.0f64).powi(2) + (50.0f64).powi(2) + (150.0f64).powi(2)) / 4.0)
            .sqrt();
    assert!((stats.stddev_ns - expected).abs() < 1e-9);
    assert!((stats.mean_ops - 15.0).abs() < 1e-9);
    let throughput = stats.ops_per_sec.expect("throughput");
    assert!((throughput - 60.0 * 1e9 / 1000.0).abs() < 1e-6);

    // Odd count median is the middle value; p95 nearest rank.
    let odd = summarize(&[sample(10, 1), sample(30, 1), sample(20, 1)]).expect("odd");
    assert!((odd.median_ns - 20.0).abs() < 1e-9);
    assert_eq!(odd.p95_ns, 30);

    // Zero-duration samples have no finite throughput but still summarize.
    let zero = summarize(&[sample(0, 5)]).expect("zero");
    assert_eq!(zero.ops_per_sec, None);

    // Invalid inputs.
    assert_eq!(summarize(&[]).expect_err("empty"), BenchError::NoSamples);
    assert_eq!(
        summarize(&[sample(1, 0)]).expect_err("zero ops"),
        BenchError::InvalidInput { field: "ops" }
    );
}

#[test]
fn reports_record_failures_and_never_fabricate_baselines() {
    let report = build_report(
        &sha('a'),
        hardware(),
        42,
        vec![
            (
                workload("editor-buffer-edits"),
                WorkloadOutcome::Measured {
                    samples: vec![sample(100, 5), sample(200, 5)],
                },
            ),
            (
                workload("unavailable-gpu"),
                WorkloadOutcome::Failed {
                    reason: "backend unavailable".to_owned(),
                },
            ),
            (
                workload("empty-run"),
                WorkloadOutcome::Measured { samples: vec![] },
            ),
        ],
        None,
    )
    .expect("report");
    assert_eq!(report.schema_version, REPORT_SCHEMA_VERSION);
    assert!(report.baseline.is_none());
    assert_eq!(report.workloads.len(), 3);
    assert_eq!(report.failed_runs.len(), 1);
    assert_eq!(report.failed_runs[0].workload, "unavailable-gpu");
    assert_eq!(report.failed_runs[0].reason, "backend unavailable");
    // Failed workload has no samples and no invented stats.
    assert!(report.workloads[1].samples.is_empty());
    assert!(report.workloads[1].stats.is_none());
    assert_eq!(report.workloads[1].failures.len(), 1);
    // Empty measurement run retains null stats rather than zeros.
    assert!(report.workloads[2].stats.is_none());
    // Measured workload has stats matching raw samples.
    let stats = report.workloads[0].stats.as_ref().expect("stats");
    assert_eq!(stats.count, 2);
    assert!((stats.mean_ns - 150.0).abs() < 1e-9);

    // JSON carries an explicit null baseline and retains raw samples.
    let json = report.to_json().expect("json");
    assert!(json.contains("\"baseline\": null"));
    assert!(json.contains("\"duration_ns\": 100"));
    let parsed = BenchmarkReport::from_json(&json).expect("parse");
    assert_eq!(parsed, report);

    // A saved report with no recorded baseline cannot be loaded as a baseline.
    assert_eq!(
        BaselineRecord::from_json_report(&json).expect_err("no baseline"),
        BenchError::BaselineUnavailable
    );

    // Tampered statistics that disagree with raw samples are rejected.
    let mut tampered = report.clone();
    if let Some(stats) = tampered.workloads[0].stats.as_mut() {
        stats.mean_ns = 1.0;
    }
    assert_eq!(
        tampered.validate().expect_err("tampered stats"),
        BenchError::InvalidInput { field: "stats" }
    );
    let mut tampered_json = report.clone();
    tampered_json.revision = "short".to_owned();
    assert_eq!(
        tampered_json.validate().expect_err("short revision"),
        BenchError::InvalidRevision
    );
    // Duplicate workload ids rejected.
    let duplicate = build_report(
        &sha('a'),
        hardware(),
        1,
        vec![
            (
                workload("same"),
                WorkloadOutcome::Measured {
                    samples: vec![sample(5, 1)],
                },
            ),
            (
                workload("same"),
                WorkloadOutcome::Measured {
                    samples: vec![sample(5, 1)],
                },
            ),
        ],
        None,
    )
    .expect_err("duplicate workload");
    assert_eq!(
        duplicate,
        BenchError::InvalidWorkload {
            reason: "duplicate workload id"
        }
    );

    // Workload failure reason must be bounded/valid.
    assert_eq!(
        build_report(
            &sha('a'),
            hardware(),
            1,
            vec![(
                workload("failed"),
                WorkloadOutcome::Failed {
                    reason: String::new()
                }
            )],
            None
        )
        .expect_err("empty reason"),
        BenchError::InvalidInput {
            field: "failure_reason"
        }
    );
}

#[test]
fn baseline_comparison_uses_only_recorded_samples() {
    let baseline = BaselineRecord::from_samples(
        "editor-buffer-edits",
        "ci-baseline",
        &sha('b'),
        hardware(),
        vec![sample(100, 5), sample(200, 5)],
    )
    .expect("baseline");
    assert_eq!(baseline.workload, "editor-buffer-edits");
    assert_eq!(baseline.stats.count, 2);

    // Same workload measured between 150 and 250 -> median 200 -> ratio 2.0 vs
    // baseline median 150? baseline [100,200] median 150.
    let report = build_report(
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
    let comparison =
        compare_to_baseline(&report, &baseline, "editor-buffer-edits").expect("compare");
    assert_eq!(comparison.workload, "editor-buffer-edits");
    assert_eq!(comparison.baseline_label, "ci-baseline");
    assert!((comparison.median_ratio - 200.0 / 150.0).abs() < 1e-9);
    assert!((comparison.mean_ratio - 200.0 / 150.0).abs() < 1e-9);
    assert!(comparison.hardware_match);
    assert!(!comparison.revision_match);

    // Baseline mismatch on workload or hardware/revision flags is explicit.
    assert_eq!(
        compare_to_baseline(&report, &baseline, "other").expect_err("wrong workload"),
        BenchError::InvalidBaseline {
            reason: "baseline belongs to a different workload"
        }
    );
    let mut other_hardware = hardware();
    other_hardware.cpu = Some("other-cpu".to_owned());
    let other_baseline = BaselineRecord::from_samples(
        "editor-buffer-edits",
        "other",
        &sha('c'),
        other_hardware,
        vec![sample(100, 5), sample(100, 5)],
    )
    .expect("baseline");
    let comparison =
        compare_to_baseline(&report, &other_baseline, "editor-buffer-edits").expect("compare");
    assert!(!comparison.hardware_match);
    assert!(comparison.revision_match);

    // No samples in a failed workload -> comparison cannot be computed.
    let failed = build_report(
        &sha('c'),
        hardware(),
        1,
        vec![(
            workload("editor-buffer-edits"),
            WorkloadOutcome::Failed {
                reason: "unavailable".to_owned(),
            },
        )],
        None,
    )
    .expect("failed report");
    assert_eq!(
        compare_to_baseline(&failed, &baseline, "editor-buffer-edits").expect_err("no samples"),
        BenchError::NoSamples
    );

    // A baseline with stats that disagree with its raw samples is rejected.
    let mut corrupt = baseline.clone();
    corrupt.stats.median_ns = 1.0;
    assert_eq!(
        corrupt.validate().expect_err("corrupt"),
        BenchError::InvalidBaseline {
            reason: "baseline stats do not match its raw samples"
        }
    );

    // A report with an explicit recorded baseline round-trips and can be loaded
    // back as a baseline.
    let mut with_baseline = report.clone();
    with_baseline.workloads[0].baseline = Some(baseline.clone());
    with_baseline.validate().expect("valid with baseline");
    let json = with_baseline.to_json().expect("json");
    let loaded = BaselineRecord::from_json_report(&json).expect("load baseline");
    assert_eq!(loaded, baseline);
    // Baseline attached to the wrong workload is rejected on validation.
    let mut mismatch = report;
    mismatch.workloads[0].baseline = Some(baseline);
    // Create a mismatch by renaming the workload in the result.
    mismatch.workloads[0].workload.id = "renamed".to_owned();
    assert_eq!(
        mismatch.validate().expect_err("mismatch"),
        BenchError::InvalidBaseline {
            reason: "baseline workload does not match result workload"
        }
    );
}

#[test]
fn builtin_workloads_run_with_real_timings_and_fixtures() {
    let workloads = builtin_workloads();
    assert_eq!(workloads.len(), 5);
    let kinds: std::collections::BTreeSet<_> = workloads.iter().map(|w| w.kind).collect();
    assert_eq!(kinds.len(), 5);
    for workload in &workloads {
        workload.validate().expect("valid builtin");
        assert!(find_builtin(&workload.id).is_some());
    }
    assert!(find_builtin("missing").is_none());

    // Each built-in workload executes and produces positive-op raw samples.
    for workload in &workloads {
        let outcome = run_builtin_workload(&workload.id, 2).expect("run");
        match outcome {
            WorkloadOutcome::Measured { samples } => {
                assert_eq!(samples.len(), 2);
                for sample in samples {
                    assert!(sample.ops > 0, "{}", workload.id);
                }
            }
            WorkloadOutcome::Failed { reason } => {
                panic!("builtin {} failed: {reason}", workload.id);
            }
        }
    }

    // Full run produces a report with baseline null and real statistics.
    let report = run_all_builtin(&sha('d'), hardware(), 2, 123).expect("run all");
    assert_eq!(report.schema_version, REPORT_SCHEMA_VERSION);
    assert!(report.baseline.is_none());
    assert!(report.failed_runs.is_empty());
    assert_eq!(report.workloads.len(), 5);
    assert_eq!(report.generated_at_ms, 123);
    for result in &report.workloads {
        assert!(result.samples.len() == 2);
        let stats = result.stats.as_ref().expect("stats");
        assert_eq!(stats.count, 2);
        assert!(stats.ops_per_sec.is_some());
    }
    let json = report.to_json().expect("json");
    let parsed = BenchmarkReport::from_json(&json).expect("parse report");
    assert_eq!(parsed, report);

    // Out-of-range arguments fail before running.
    assert_eq!(
        run_builtin_workload("editor-buffer-edits", 0).expect_err("zero"),
        BenchError::InvalidInput {
            field: "iterations"
        }
    );
    assert_eq!(
        run_builtin_workload("editor-buffer-edits", MAX_ITERATIONS + 1).expect_err("too many"),
        BenchError::LimitExceeded {
            limit: MAX_ITERATIONS as usize
        }
    );
    assert_eq!(
        run_builtin_workload("does-not-exist", 1).expect_err("unknown"),
        BenchError::InvalidWorkload {
            reason: "unknown built-in workload id"
        }
    );
}

#[test]
fn cli_lists_runs_and_fails_closed() {
    let bin = env!("CARGO_BIN_EXE_atto-bench");
    let list = std::process::Command::new(bin)
        .arg("list")
        .output()
        .expect("list");
    assert!(list.status.success());
    let text = String::from_utf8_lossy(&list.stdout);
    for workload in builtin_workloads() {
        assert!(text.contains(&workload.id));
        assert!(text.contains(workload.kind.slug()));
    }

    let revision = sha('e');
    let run = std::process::Command::new(bin)
        .args(["run", "--revision", &revision, "--iterations", "1"])
        .output()
        .expect("run");
    assert!(run.status.success(), "{run:?}");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("\"revision\""));
    assert!(stdout.contains("\"baseline\": null"));
    assert!(stdout.contains("\"editor-buffer-edits\""));
    assert!(stdout.contains("\"duration_ns\""));
    let report = BenchmarkReport::from_json(&stdout).expect("cli report parses");
    assert_eq!(report.revision, revision);
    assert!(report.baseline.is_none());
    assert_eq!(report.workloads.len(), 5);

    // Saving the fresh report and passing it as --baseline fails because it has
    // no recorded baseline (never fabricated).
    let tmp = std::env::temp_dir().join(format!("atto-bench-cli-{}.json", std::process::id()));
    std::fs::write(&tmp, stdout.as_bytes()).expect("write tmp");
    let baseline_attempt = std::process::Command::new(bin)
        .args([
            "run",
            "--revision",
            &revision,
            "--iterations",
            "1",
            "--baseline",
            tmp.to_str().expect("tmp path"),
        ])
        .output()
        .expect("baseline attempt");
    assert!(!baseline_attempt.status.success());
    assert!(
        String::from_utf8_lossy(&baseline_attempt.stderr).contains("BENCH_BASELINE_UNAVAILABLE")
    );
    let _ = std::fs::remove_file(&tmp);

    // Invalid revision fails.
    let bad_revision = std::process::Command::new(bin)
        .args(["run", "--revision", "main", "--iterations", "1"])
        .output()
        .expect("bad revision");
    assert!(!bad_revision.status.success());
    assert!(String::from_utf8_lossy(&bad_revision.stderr).contains("BENCH_INVALID_REVISION"));

    // run-one unknown workload fails.
    let unknown = std::process::Command::new(bin)
        .args(["run-one", "--revision", &revision, "--workload", "unknown"])
        .output()
        .expect("unknown");
    assert!(!unknown.status.success());

    // run-one known workload succeeds with a report.
    let one = std::process::Command::new(bin)
        .args([
            "run-one",
            "--revision",
            &revision,
            "--workload",
            "index-atto-fixtures",
            "--iterations",
            "1",
        ])
        .output()
        .expect("run one");
    assert!(one.status.success(), "{one:?}");
    let one_report =
        BenchmarkReport::from_json(&String::from_utf8_lossy(&one.stdout)).expect("one report");
    assert_eq!(one_report.workloads.len(), 1);
    assert_eq!(one_report.workloads[0].workload.id, "index-atto-fixtures");
    assert!(one_report.workloads[0].stats.is_some());

    // Missing command/usage errors exit nonzero without panicking.
    let usage = std::process::Command::new(bin)
        .arg("nonsense")
        .output()
        .expect("usage");
    assert!(!usage.status.success());
}
