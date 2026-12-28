//! `atto-bench` command line front end for the benchmark evidence harness.

use std::process::ExitCode;

use atto_studio_benchmarks::{
    build_report, builtin_workloads, find_builtin, run_all_builtin, run_builtin_workload,
    BaselineRecord, Hardware, WorkloadOutcome,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(1)
        }
    }
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Result<Option<&'a str>, String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter
                .next()
                .map(|value| Some(value.as_str()))
                .ok_or_else(|| format!("missing value for {flag}"));
        }
    }
    Ok(None)
}

fn run(args: &[String]) -> Result<String, String> {
    match args.first().map(String::as_str).unwrap_or("") {
        "list" => {
            let mut out = String::new();
            for workload in builtin_workloads() {
                out.push_str(&format!(
                    "{}\t{}\t{}\n",
                    workload.id, workload.kind, workload.description
                ));
            }
            Ok(out.trim_end().to_owned())
        }
        "run" => {
            let revision = flag_value(args, "--revision")?
                .ok_or("usage: atto-bench run --revision <40-char-sha> [--iterations N] [--baseline <report.json>]")?;
            let iterations = match flag_value(args, "--iterations")? {
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| "invalid --iterations value".to_owned())?,
                None => 5,
            };
            let hardware = Hardware::host();
            let mut report = run_all_builtin(revision, hardware, iterations, 0)
                .map_err(|error| error.to_string())?;
            if let Some(baseline_path) = flag_value(args, "--baseline")? {
                let text = std::fs::read_to_string(baseline_path)
                    .map_err(|_| "cannot read baseline report".to_owned())?;
                let baseline =
                    BaselineRecord::from_json_report(&text).map_err(|error| error.to_string())?;
                if let Some(result) = report
                    .workloads
                    .iter_mut()
                    .find(|result| result.workload.id == baseline.workload)
                {
                    result.baseline = Some(baseline);
                } else {
                    return Err("baseline workload is not part of this run".to_owned());
                }
            }
            report.to_json().map_err(|error| error.to_string())
        }
        "run-one" => {
            let revision = flag_value(args, "--revision")?.ok_or(
                "usage: atto-bench run-one --revision <sha> --workload <id> [--iterations N]",
            )?;
            let workload_id = flag_value(args, "--workload")?.ok_or("missing --workload")?;
            let iterations = match flag_value(args, "--iterations")? {
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| "invalid --iterations value".to_owned())?,
                None => 5,
            };
            let workload = find_builtin(workload_id).ok_or("unknown workload id")?;
            let outcome =
                run_builtin_workload(workload_id, iterations).map_err(|error| error.to_string())?;
            let measured = !matches!(outcome, WorkloadOutcome::Failed { .. });
            let report = build_report(
                revision,
                Hardware::host(),
                0,
                vec![(workload, outcome)],
                None,
            )
            .map_err(|error| error.to_string())?;
            if !measured {
                // Report still serializes with recorded failure; exit status
                // remains success because evidence was produced.
            }
            report.to_json().map_err(|error| error.to_string())
        }
        _ => Err("usage: atto-bench <list|run|run-one> [options]".to_owned()),
    }
}
