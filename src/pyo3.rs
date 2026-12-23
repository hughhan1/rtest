//! Python bindings for rtest library.

use clap::Parser;
use pyo3::prelude::*;
use std::env;
use std::ops::ControlFlow;
use std::path::PathBuf;

use crate::cli::{exit_codes, Args, Runner};
use crate::collection::nodes::Collection;
use crate::config::{read_pytest_config, PytestConfig};
use crate::runner::PytestRunner;
use crate::scheduler::DistributionMode;
use crate::{
    collect_tests_rust, determine_worker_count, display_collection_results, execute_native,
    execute_tests, execute_tests_parallel, subproject, NativeRunnerConfig, ParallelExecutionConfig,
};
use std::num::NonZeroUsize;

/// Get the current working directory, returning an error message on failure.
fn get_current_dir() -> Result<PathBuf, String> {
    env::current_dir().map_err(|e| format!("Failed to get current directory: {e}"))
}

/// Get the current Python executable path from sys.executable
fn get_python_executable(py: Python) -> String {
    py.import("sys")
        .and_then(|sys| sys.getattr("executable"))
        .and_then(|exe| exe.extract::<String>())
        .unwrap_or_else(|_| "python3".to_string())
}

#[pyfunction]
#[pyo3(signature = (pytest_args=None))]
fn run_tests(py: Python, pytest_args: Option<Vec<String>>) -> i32 {
    let pytest_args = pytest_args.unwrap_or_default();

    // Use the current Python executable
    let mut runner = PytestRunner::new(get_python_executable(py), &[]);

    // Determine root path: if the first argument is a path and not a pytest flag, use it
    let (rootpath, filtered_args) = match pytest_args.first() {
        Some(first_arg)
            if !first_arg.starts_with('-') && std::path::Path::new(first_arg).exists() =>
        {
            // First argument is a path, use it as root and remove it from pytest args
            let path = PathBuf::from(first_arg);
            let remaining_args = pytest_args.into_iter().skip(1).collect();
            (path, remaining_args)
        }
        _ => match get_current_dir() {
            Ok(dir) => (dir, pytest_args),
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        },
    };

    let config = read_pytest_config(&rootpath, &filtered_args);
    let test_nodes =
        match collect_and_display(&rootpath, &config, &filtered_args, &mut std::io::sink()) {
            ControlFlow::Continue(collection) => collection.test_nodes,
            ControlFlow::Break(code) => return code,
        };

    runner.initial_args.extend(config.pattern_args);
    execute_tests(
        &runner.program,
        &runner.initial_args,
        test_nodes,
        filtered_args,
        Some(&rootpath),
        &runner.env_vars,
    )
}

fn collect_and_display(
    rootpath: &std::path::Path,
    config: &PytestConfig,
    paths: &[String],
    report: &mut dyn std::io::Write,
) -> ControlFlow<i32, Collection> {
    let collection = collect_tests_rust(rootpath, config, paths).unwrap_or_else(|missing| {
        eprintln!("ERROR: file or directory not found: {}", missing.display());
        std::process::exit(exit_codes::USAGE_ERROR);
    });

    display_collection_results(&collection);
    if let Err(error) = collection.write_cannot_expand_report(report) {
        eprintln!("ERROR: cannot write cannot-expand report: {error}");
        return ControlFlow::Break(exit_codes::TESTS_FAILED);
    }

    // Exit early if there are collection errors
    if !collection.errors.is_empty() {
        return ControlFlow::Break(exit_codes::TESTS_FAILED);
    }

    if collection.test_nodes.is_empty() {
        println!("No tests found.");
        return ControlFlow::Break(exit_codes::OK);
    }

    ControlFlow::Continue(collection)
}

fn collect_cli_tests(rootpath: &std::path::Path, config: &PytestConfig, args: &Args) -> Collection {
    let mut report = args.report_writer().unwrap_or_else(|error| {
        eprintln!("ERROR: cannot open cannot-expand report: {error}");
        std::process::exit(exit_codes::TESTS_FAILED);
    });
    let collection = match collect_and_display(rootpath, config, &args.files, &mut report) {
        ControlFlow::Continue(collection) => collection,
        ControlFlow::Break(code) => std::process::exit(code),
    };

    // Exit after collection if --collect-only flag is set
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

    let rootpath = match get_current_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(exit_codes::TESTS_FAILED);
        }
    };

    // Get Python executable from sys.executable
    let python_executable = get_python_executable(py);

    let pytest_config = read_pytest_config(&rootpath, &args.files);

    match args.runner {
        Runner::Native => {
            let collection = collect_cli_tests(&rootpath, &pytest_config, &args);
            let config = NativeRunnerConfig {
                python_executable,
                root_path: rootpath,
                num_workers: worker_count,
                discovery: pytest_config.discovery,
            };

            // Workers discover each module's tests themselves, so they get modules, not node IDs.
            let exit_code = execute_native(&config, collection.modules);
            std::process::exit(exit_code);
        }
        Runner::Pytest => {
            // Legacy pytest-based runner
            let mut runner = PytestRunner::new(python_executable, &args.env);

            let collection = collect_cli_tests(&rootpath, &pytest_config, &args);
            runner.initial_args.extend(pytest_config.pattern_args);

            let exit_code =
                if worker_count == NonZeroUsize::MIN || args.dist == DistributionMode::No {
                    // Group tests by subproject
                    let test_groups =
                        subproject::group_tests_by_subproject(&rootpath, collection.test_nodes);

                    let mut overall_exit_code = 0;

                    for (subproject_root, tests) in test_groups {
                        let code = execute_tests(
                            &runner.program,
                            &runner.initial_args,
                            tests,
                            vec![],
                            Some(&subproject_root),
                            &runner.env_vars,
                        );

                        if code != 0 {
                            overall_exit_code = code;
                        }
                    }

                    overall_exit_code
                } else {
                    let config = ParallelExecutionConfig {
                        program: &runner.program,
                        initial_args: &runner.initial_args,
                        worker_count,
                        dist_mode: args.dist,
                        rootpath: &rootpath,
                        env_vars: &runner.env_vars,
                    };
                    execute_tests_parallel(&config, collection.test_nodes)
                };
            std::process::exit(exit_code);
        }
    }
}

#[pymodule]
pub fn _rtest(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(run_tests, m)?)?;
    m.add_function(wrap_pyfunction!(main_cli_with_args, m)?)?;
    Ok(())
}
