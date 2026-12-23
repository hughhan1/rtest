//! Python bindings for rtest library.

use clap::Parser;
use pyo3::prelude::*;
use std::env;
use std::path::Path;

use crate::cli::{exit_codes, Args, Runner};
use crate::collection::nodes::Collection;
use crate::config::{read_pytest_config, PytestConfig};
use crate::runner::{combine_exit_codes, PytestRunner};
use crate::scheduler::DistributionMode;
use crate::{
    collect_tests_rust, determine_worker_count, display_collection_results, execute_native,
    subproject, NativeRunnerConfig,
};
use std::num::NonZeroUsize;

/// Get the current Python executable path from sys.executable
fn get_python_executable(py: Python) -> String {
    py.import("sys")
        .and_then(|sys| sys.getattr("executable"))
        .and_then(|exe| exe.extract::<String>())
        .unwrap_or_else(|_| "python3".to_string())
}

/// The tests to run. Exits when there are none, when collection fails and after `--collect-only`.
fn collect_tests(rootpath: &Path, config: &PytestConfig, args: &Args) -> Collection {
    let mut report = args.report_writer().unwrap_or_else(|error| {
        eprintln!("ERROR: cannot open cannot-expand report: {error}");
        std::process::exit(exit_codes::TESTS_FAILED);
    });
    let collection = collect_tests_rust(rootpath, config, &args.files).unwrap_or_else(|missing| {
        eprintln!("ERROR: file or directory not found: {}", missing.display());
        std::process::exit(exit_codes::USAGE_ERROR);
    });

    display_collection_results(&collection);
    if let Err(error) = collection.write_cannot_expand_report(&mut report) {
        eprintln!("ERROR: cannot write cannot-expand report: {error}");
        std::process::exit(exit_codes::TESTS_FAILED);
    }

    if !collection.errors.is_empty() {
        std::process::exit(exit_codes::TESTS_FAILED);
    }
    if collection.test_nodes.is_empty() {
        println!("No tests found.");
        std::process::exit(exit_codes::OK);
    }
    if args.collect_only {
        std::process::exit(exit_codes::OK);
    }

    collection
}

#[pyfunction]
fn main_cli_with_args(py: Python, argv: Vec<String>) {
    // Prepend program name for clap parsing
    let mut full_args = vec!["rtest".to_string()];
    full_args.extend(argv);
    let args = Args::parse_from(full_args);

    let worker_count = determine_worker_count(args.numprocesses, args.maxprocesses);

    let rootpath = env::current_dir().unwrap_or_else(|error| {
        eprintln!("Failed to get current directory: {error}");
        std::process::exit(exit_codes::TESTS_FAILED);
    });

    // Get Python executable from sys.executable
    let python_executable = get_python_executable(py);

    let pytest_config = read_pytest_config(&rootpath, &args.files);
    let env_vars = args.env_vars();

    let collection = collect_tests(&rootpath, &pytest_config, &args);

    let exit_code = match args.runner {
        Runner::Native => {
            let config = NativeRunnerConfig {
                python_executable,
                root_path: rootpath,
                num_workers: worker_count,
                discovery: pytest_config.discovery,
                env_vars,
            };
            // Workers discover each module's tests themselves, so they get modules, not node IDs.
            execute_native(&config, collection.modules)
        }
        Runner::Pytest => {
            let runner = PytestRunner::new(python_executable, pytest_config.pattern_args, env_vars);
            let tests = collection.into_pytest_args();
            if worker_count == NonZeroUsize::MIN || args.dist == DistributionMode::No {
                let groups = subproject::group_tests_by_subproject(&rootpath, tests);
                combine_exit_codes(
                    groups
                        .iter()
                        .map(|(directory, tests)| runner.execute_tests(directory, tests)),
                )
            } else {
                runner.execute_tests_parallel(&rootpath, tests, worker_count, args.dist)
            }
        }
    };
    std::process::exit(exit_code);
}

#[pymodule]
pub fn _rtest(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(main_cli_with_args, m)?)?;
    Ok(())
}
