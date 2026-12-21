# atto-studio-benchmarks

Reproducible performance benchmarks for [Atto Studio](https://github.com/atto-studio), a native Rust desktop IDE and model-independent agent harness.

## Status

> Status: local hardened benchmark evidence harness and `atto-bench` CLI. Built-in workloads are synthetic in-process micro-workloads, not desktop IDE measurements. Nothing is published; Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.

## Implementation status

- Pinned full-SHA revision validation, hardware metadata and raw per-iteration sample retention; statistics are derived only from raw samples.
- Failed workload attempts recorded with stable reasons and never counted as measurements.
- Explicit no-fabricated-baseline semantics: `baseline` is `null` unless a previously recorded report is supplied; comparison refuses when absent.
- Five deterministic built-in synthetic micro-workloads (buffer editing, line formatting, `.atto` fixture indexing, JSON envelope processing, agent message accounting) with real host timings.
- CLI: `atto-bench list|run|run-one`, with baseline loading only from reports that explicitly contain a recorded baseline.

## Build and test

Use a current stable Rust toolchain (verified with rustc/cargo 1.98.0):

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

## Verification record

- Date: 2026-12-20
- Platform: macOS 26.6.2 arm64 (Apple Silicon)
- Toolchain: rustc 1.98.0 (88d9e12ae 2026-08-18), cargo 1.98.0 (797e8a9bc 2026-08-05)
- Implementation revision: `5196bb28d010bec985a968ea7d030fcb9b40061a` (this README status update is the following documentation-only commit)
- Source audit: no `LICENSE` file added (licensing pending); `#![forbid(unsafe_code)]`; crate lints deny `clippy::all` and `missing_docs`; shell-interpolation greps clean; `src` has no `unwrap`/`expect` (test code uses `expect` only in tests).
- Evidence labels: `VERIFIED` = command executed locally with the stated outcome; `FAILED` = executed and failed (none at final verification); `NOT_EXECUTED` = not run or not available.

| Check | Outcome |
| --- | --- |
| Formatting: `cargo fmt --all -- --check` | VERIFIED (pass) |
| Lints: `cargo clippy --all-targets --all-features -- -D warnings` | VERIFIED (pass) |
| Tests: `cargo test --all-targets --all-features` | VERIFIED (6 passed, 0 failed) |
| `attoc --check fixtures/atto/main.atto` | VERIFIED (passed) |
| `attoc --check fixtures/atto/math.atto` | NOT_EXECUTED standalone: module file has no `main()` entrypoint |
| GitHub Actions CI on `ubuntu-latest` | VERIFIED (run 50699868435 passed for revision `1ea9dcb1c1ad96b708aeb32eb5f366c6ae33e537`) |
| Windows builds/tests | NOT_EXECUTED (no Windows runner configured) |

## Known limitations and non-claims

- Built-in workloads are synthetic in-process micro-benchmarks; they are not measurements of the desktop IDE, terminal UI or runtime services, and no performance claims are made.
- Baseline comparisons require an explicitly recorded baseline report; no baselines are bundled or invented.
- Linux CI passed on GitHub Actions; Windows execution is NOT_EXECUTED.


## Scope

- Editor latency
- terminal throughput
- indexing
- startup and memory
- agent overhead

## Security and correctness requirements

Pin revisions, workload, hardware and measurement method; report variance and failed runs; never fabricate baseline numbers.

## Qualification criteria

Run repeatable fixtures and retain raw measurements; distinguish unexecuted benchmarks. Record exact revisions, commands and actual outcomes. Unexecuted checks remain NOT_EXECUTED.

## First implementation milestone

Record raw baseline measurements with hardware and pinned revisions.

## Ecosystem

- [Desktop IDE](https://github.com/atto-studio/atto-studio.rs): source files, agent chats and terminal tabs in one Rust workspace.
- [Harness](https://github.com/atto-studio/atto-harness.rs): model-independent execution.
- [Internal protocol](https://github.com/atto-studio/atto-studio-protocol.rs): versioned contracts.
- [Atto language and tooling](https://github.com/atto-lang): canonical language and developer services.

## Engineering principles

Local-first, explicit permissions, bounded resources, reproducible evidence and clear ownership boundaries. Do not duplicate desktop components or upstream compiler tooling.

## Roadmap

1. Establish documentation.
2. Define architecture, schemas and fixtures.
3. Implement and qualify the first milestone with positive and negative tests.

## Contributing

Use focused pull requests, document limitations and distinguish executed tests from planned work. Licensing remains pending; public visibility is not a license grant. Report suspected vulnerabilities privately to maintainers; a dedicated disclosure channel is pending. Never commit credentials or private source.
