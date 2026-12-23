//! Integration between Rust collection and pytest execution.

use crate::collection::error::CollectionError;
use crate::collection::nodes::{Collection, Session};
use crate::config::PytestConfig;
#[cfg(feature = "extension-module")]
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(feature = "extension-module")]
impl Collection {
    pub(crate) fn write_cannot_expand_report(&self, writer: &mut dyn Write) -> io::Result<()> {
        self.warnings
            .iter()
            .filter_map(|warning| warning.cannot_expand_nodeid.as_deref())
            .try_for_each(|nodeid| writeln!(writer, "rtest-cannot-expand: {nodeid}"))?;
        writer.flush()
    }
}

/// Collect the tests below `rootpath`, or only those in `args` when given. Fails with the first of these
/// paths that does not exist.
pub fn collect_tests_rust(
    rootpath: &Path,
    config: &PytestConfig,
    args: &[String],
) -> Result<Collection, PathBuf> {
    Session::new(rootpath, config).collect(args)
}

/// Display collection results in a format similar to pytest
pub fn display_collection_results(collection: &Collection) {
    // ANSI color codes
    const RED: &str = "\x1b[31m";
    const BOLD_RED: &str = "\x1b[1;31m";
    const YELLOW: &str = "\x1b[33m";
    const RESET: &str = "\x1b[0m";

    if !collection.errors.is_empty() {
        println!(
            "===================================== ERRORS ======================================"
        );
        for (nodeid, error) in &collection.errors {
            println!("{BOLD_RED}_ ERROR collecting {nodeid} _{RESET}");
            match error {
                CollectionError::ParseError(msg) => {
                    println!("{RED}E   {msg}{RESET}");
                }
                CollectionError::ImportError(msg) => {
                    println!("{RED}E   ImportError: {msg}{RESET}");
                }
                CollectionError::IoError(e) => {
                    println!("{RED}E   IO Error: {e}{RESET}");
                }
            }
        }
        println!(
            "!!!!!!!!!!!!!!!!!!!!! Warning: {} errors during collection !!!!!!!!!!!!!!!!!!!!!",
            collection.errors.len()
        );
    }

    let item_count = collection.test_nodes.len();
    let error_count = collection.errors.len();
    let warning_count = collection.warnings.len();

    if item_count == 0 && error_count == 0 {
        println!("No tests collected.");
    } else {
        let summary_parts: Vec<String> = [
            (item_count, "collected ", "item"),
            (error_count, "", "error"),
            (warning_count, "", "warning"),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, prefix, label)| {
            format!(
                "{prefix}{count} {label}{}",
                if count == 1 { "" } else { "s" }
            )
        })
        .collect();

        println!("{}", summary_parts.join(" / "));

        if !collection.test_nodes.is_empty() {
            println!();
            for node in &collection.test_nodes {
                println!("  {node}");
            }
        }
    }

    // Display warnings after the test list
    if !collection.warnings.is_empty() {
        println!();
        println!(
            "=============================== warnings summary ==============================="
        );
        for warning in &collection.warnings {
            println!("{YELLOW}{warning}{RESET}");
        }
        println!("-- Docs: https://docs.pytest.org/en/stable/how-to/capture-warnings.html");
    }
}
