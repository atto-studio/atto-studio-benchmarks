# Additive notes — 2026-12-20

## What was added

- `tests/additive_contracts.rs` — 9 new integration tests exercising only
  the public API, covering cases not asserted by `tests/benchmarks.rs`:
  - `summarize` percentile ranks at 20 and 100 samples, single-sample
    statistics, unsorted input, zero-op invalidation, and the
    `MAX_SAMPLES` boundary.
  - Revision and text boundaries (39/41-char SHAs, non-hex, hardware label
    and memory edges).
  - Workload validation boundaries: 64/65-char ids, `MAX_ARGV`, long/NUL
    argv entries, and long descriptions.
  - `build_report` limits: more than `MAX_WORKLOADS` outcomes, zero-op
    measured samples, and over-long failure reasons.
  - Baseline loading distinctions: workload-level baselines are found by
    `BaselineRecord::from_json_report` but not by report-level-only
    `BenchmarkReport::load_baseline`; identical baselines at both levels
    are accepted, distinct ones are rejected.
  - `compare_to_baseline` with a zero-median baseline and with a workload
    absent from the report.
  - Report JSON schema rejection, unknown-field denial, oversized input,
    and `to_json` refusing empty notes.
  - Built-in kind slugs, case-sensitive lookup, and the indexing workload
    at one iteration.
  - CLI failures: missing `--revision`/`--workload`, non-numeric and zero
    iterations, missing flag values, and a nonexistent `--baseline` file.
- `fixtures/additive/additive.atto` — a new module-only Atto fixture
  following the exact syntax of `fixtures/atto/math.atto` (`use namespace`,
  private `fnc`, `pub fnc`). It has no `main()` entrypoint, like
  `math.atto`. The built-in indexing workload reads only
  `fixtures/atto/`, so this fixture is inert documentation/example material
  and is not executed by the harness.

No existing file was modified and no dependency was added.

## Remaining gaps

- Windows builds/tests are **NOT_EXECUTED** (no Windows runner configured);
  only Linux CI and local macOS execution have been observed.
- Licensing is **pending**: no `LICENSE` file exists and public visibility
  is not a license grant.
- The crate is `publish = false`; nothing is published.
- Built-in workloads are synthetic in-process micro-workloads, not desktop
  IDE measurements; no performance claims are made and no baselines are
  bundled or fabricated.

## Future work

1. Add a real (non-synthetic) workload behind the existing `Workload`
   contract, with raw samples retained, once a stable desktop binary
   revision can be pinned.
2. Add a Windows CI runner and record its outcome instead of
   NOT_EXECUTED, including the indexing workload against the fixture set.
3. Decide and record a license, then revisit `publish = false` only after
   the report schema is frozen.
