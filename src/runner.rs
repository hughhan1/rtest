//! Runs collected tests in pytest processes.

use crate::{subproject, DistributionMode};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::thread;

pub struct PytestRunner {
    program: String,
    pattern_args: Vec<String>,
    env_vars: Vec<(String, String)>,
}

impl PytestRunner {
    /// Launch pytest through the Python interpreter `program`, with the arguments from
    /// `PytestConfig::pattern_args` and with `KEY=VALUE` entries added to its environment.
    pub fn new(program: String, pattern_args: Vec<String>, env_vars: &[String]) -> Self {
        Self {
            program,
            pattern_args,
            env_vars: parse_env_vars(env_vars),
        }
    }

    fn command(
        &self,
        working_dir: &Path,
        test_nodes: &[String],
        pytest_args: &[String],
    ) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(["-m", "pytest"])
            .args(&self.pattern_args)
            .envs(self.env_vars.iter().map(|(key, value)| (key, value)))
            .current_dir(working_dir)
            // Keep pytest from searching parent directories for configuration, including
            // protected system directories on Windows.
            .arg("--rootdir")
            .arg(working_dir)
            .args(test_nodes)
            .args(pytest_args);
        command
    }

    /// Run the tests in one pytest process that writes straight to this process's output.
    pub fn execute_tests(
        &self,
        working_dir: &Path,
        test_nodes: &[String],
        pytest_args: &[String],
    ) -> i32 {
        match self.command(working_dir, test_nodes, pytest_args).status() {
            Ok(status) => exit_code(status, "Pytest process"),
            Err(error) => {
                eprintln!("Failed to execute pytest command: {error}");
                1
            }
        }
    }

    /// Run each subproject's tests in up to `worker_count` pytest processes, printing the captured
    /// output worker by worker once all have finished.
    pub fn execute_tests_parallel(
        &self,
        rootpath: &Path,
        test_nodes: Vec<String>,
        worker_count: NonZeroUsize,
        dist_mode: DistributionMode,
    ) -> i32 {
        let batches: Vec<(PathBuf, Vec<String>)> =
            subproject::group_tests_by_subproject(rootpath, test_nodes)
                .into_iter()
                .flat_map(|(directory, tests)| {
                    dist_mode
                        .distribute_tests(tests, worker_count)
                        .into_iter()
                        .map(move |batch| (directory.clone(), batch))
                })
                .collect();

        let results: Vec<_> = thread::scope(|scope| {
            let workers: Vec<_> = batches
                .iter()
                .map(|(directory, tests)| {
                    scope.spawn(move || self.command(directory, tests, &[]).output())
                })
                .collect();
            workers.into_iter().map(|worker| worker.join()).collect()
        });

        let mut overall_exit_code = 0;
        for (worker_id, result) in results.into_iter().enumerate() {
            println!("=== Worker {worker_id} ===");
            let code = match result {
                Ok(Ok(output)) => {
                    print!("{}", String::from_utf8_lossy(&output.stdout));
                    eprint!("{}", String::from_utf8_lossy(&output.stderr));
                    exit_code(output.status, "Worker")
                }
                Ok(Err(error)) => {
                    eprintln!("Failed to execute command: {error}");
                    1
                }
                Err(_) => {
                    eprintln!("Worker thread panicked");
                    1
                }
            };
            if code != 0 {
                overall_exit_code = code;
            }
        }
        overall_exit_code
    }
}

/// The process's exit code, or 1 when a signal ended it.
fn exit_code(status: ExitStatus, process: &str) -> i32 {
    status.code().unwrap_or_else(|| {
        eprintln!("{process} terminated: {status}");
        1
    })
}

fn parse_env_vars(env_vars: &[String]) -> Vec<(String, String)> {
    env_vars
        .iter()
        .filter_map(|env_var| {
            let parsed = env_var.split_once('=');
            if parsed.is_none() {
                eprintln!("Warning: Invalid environment variable format: {env_var}");
            }
            parsed.map(|(key, value)| (key.into(), value.into()))
        })
        .collect()
}
