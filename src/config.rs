//! Configuration parsing for pytest settings from pyproject.toml

use crate::python_discovery::{pattern::NamePattern, TestDiscoveryConfig};
use std::path::{Path, PathBuf};
use toml::Value;

/// Pytest options from pyproject.toml, with pytest's defaults for unset ones.
#[derive(Debug, Clone)]
pub struct PytestConfig {
    /// Glob patterns for the paths to search for tests
    pub testpaths: Vec<String>,
    /// Glob patterns for directories that are not searched
    pub norecursedirs: Vec<NamePattern>,
    /// Glob patterns for test file names (e.g., "test_*.py", "*_test.py")
    pub python_files: Vec<NamePattern>,
    /// Patterns for test class and test function names
    pub discovery: TestDiscoveryConfig,
    /// Arguments that give pytest the configured patterns, because a pytest process started in a
    /// subproject reads that subproject's configuration instead
    pub pattern_args: Vec<String>,
}

impl Default for PytestConfig {
    fn default() -> Self {
        let norecursedirs = [
            "*.egg",
            ".*",
            "_darcs",
            "build",
            "CVS",
            "dist",
            "node_modules",
            "venv",
            "{arch}",
        ];
        Self {
            testpaths: vec![],
            norecursedirs: norecursedirs.map(NamePattern::from).into(),
            python_files: vec!["test_*.py".into(), "*_test.py".into()],
            discovery: TestDiscoveryConfig::default(),
            pattern_args: vec![],
        }
    }
}

/// Files that pytest reads instead of pyproject.toml when they exist.
const PRECEDING_CONFIG_FILES: [&str; 4] =
    ["pytest.toml", ".pytest.toml", "pytest.ini", ".pytest.ini"];

/// Read the options for a run in `root_path` with these paths as arguments. Like pytest, this uses the
/// closest configuration at or above their common directory.
pub fn read_pytest_config(root_path: &Path, args: &[String]) -> PytestConfig {
    let mut config = PytestConfig::default();
    let Some(ini_options) = common_directory(root_path, args)
        .ancestors()
        .take_while(|directory| directory.starts_with(root_path))
        .find_map(read_ini_options)
    else {
        return config;
    };

    config.testpaths = read_args(&ini_options, "testpaths").unwrap_or_default();
    for (name, option) in [
        ("norecursedirs", &mut config.norecursedirs),
        ("python_files", &mut config.python_files),
        ("python_classes", &mut config.discovery.python_classes),
        ("python_functions", &mut config.discovery.python_functions),
    ] {
        let Some(configured) = read_args(&ini_options, name) else {
            continue;
        };
        *option = configured.iter().map(|text| text.as_str().into()).collect();
        if let Ok(value) = shlex::try_join(configured.iter().map(String::as_str)) {
            config
                .pattern_args
                .extend(["-o".into(), format!("{name}={value}")]);
        }
    }

    config
}

fn common_directory(root_path: &Path, args: &[String]) -> PathBuf {
    args.iter()
        .map(|arg| {
            let mut path = root_path.join(arg);
            if !path.is_dir() {
                path.pop();
            }
            path
        })
        .reduce(|common, path| {
            let shared = common.components().zip(path.components());
            shared
                .take_while(|(left, right)| left == right)
                .map(|(component, _)| component)
                .collect()
        })
        .unwrap_or_else(|| root_path.to_path_buf())
}

/// The options that pytest reads in this directory. They are empty if another file takes precedence.
fn read_ini_options(directory: &Path) -> Option<Value> {
    if PRECEDING_CONFIG_FILES
        .iter()
        .any(|name| directory.join(name).exists())
    {
        return Some(Value::Table(toml::Table::new()));
    }
    let content = std::fs::read_to_string(directory.join("pyproject.toml")).ok()?;
    // Python reads line endings in multi-line strings as `\n`.
    let document: Value = toml::from_str(&content.replace("\r\n", "\n")).ok()?;
    let ini_options = document.get("tool")?.get("pytest")?.get("ini_options")?;
    Some(ini_options.clone())
}

/// Read an option that pytest accepts as a list or as one string that it splits like a shell.
fn read_args(ini_options: &Value, key: &str) -> Option<Vec<String>> {
    match ini_options.get(key)? {
        Value::Array(values) => Some(
            values
                .iter()
                .filter_map(|value| value.as_str().map(ToString::to_string))
                .collect(),
        ),
        Value::String(values) => shlex::split(values),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn overlays_configured_options_on_pytest_defaults() {
        let defaults = (
            vec![],
            vec!["test_*.py", "*_test.py"],
            vec!["Test*"],
            vec!["test*"],
        );
        let configured = (
            vec!["tests", "test"],
            vec!["check_*.py", "*_test.py"],
            vec!["Check*", "*Suite"],
            vec!["check_*", "it_"],
        );
        for (options, expected) in [
            (r#"filterwarnings = ["error"]"#, &defaults),
            (
                r#"
                testpaths = ["tests", "test"]
                python_files = ["check_*.py", "*_test.py"]
                python_classes = ["Check*", "*Suite"]
                python_functions = ["check_*", "it_"]
                "#,
                &configured,
            ),
            (
                r#"
                testpaths = "tests test"
                python_files = "'check_*.py' *_test.py"
                python_classes = "Check* *Suite"
                python_functions = "check_* it_"
                "#,
                &configured,
            ),
            (
                "testpaths = \"tests test\"\r\npython_files = \"\"\"\r\ncheck_*.py\r\n*_test.py\"\"\"\r\n\
                 python_classes = \"Check* *Suite\"\r\npython_functions = \"check_* it_\"\r\n",
                &configured,
            ),
        ] {
            let project = TempDir::new().expect("temporary project");
            fs::write(
                project.path().join("pyproject.toml"),
                format!("[tool.pytest.ini_options]\n{options}"),
            )
            .expect("write configuration");

            let config = read_pytest_config(project.path(), &[]);
            let texts = |patterns: &[NamePattern]| -> Vec<String> {
                patterns
                    .iter()
                    .map(|pattern| pattern.as_str().to_string())
                    .collect()
            };
            let (testpaths, python_files, python_classes, python_functions) = expected;
            assert_eq!(&config.testpaths, testpaths);
            assert_eq!(&texts(&config.python_files), python_files);
            assert_eq!(&texts(&config.discovery.python_classes), python_classes);
            assert_eq!(&texts(&config.discovery.python_functions), python_functions);
        }
    }
}
