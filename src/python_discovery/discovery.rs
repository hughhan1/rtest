//! Test discovery types and main entry point.

use crate::collection::error::{CollectionError, CollectionResult, CollectionWarning};
use crate::python_discovery::cases::{CannotExpandReason, CasesExpansion};
use crate::python_discovery::constant_resolver::ConstantResolver;
use crate::python_discovery::module_resolver::ModuleResolver;
use crate::python_discovery::pattern::NamePattern;
use crate::python_discovery::semantic_analyzer::SemanticTestDiscovery;
use ruff_python_parser::parse_module;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Information about a discovered test
#[derive(Debug, Clone)]
pub struct TestInfo {
    pub name: String,
    pub class_name: Option<String>,
    /// Test cases expansion result from parsing decorators.
    pub cases_expansion: CasesExpansion,
}

impl TestInfo {
    pub(crate) fn base_nodeid(&self, module_nodeid: &str) -> String {
        if let Some(class_name) = &self.class_name {
            format!("{}::{}::{}", module_nodeid, class_name, self.name)
        } else {
            format!("{}::{}", module_nodeid, self.name)
        }
    }

    /// Expand static cases into node IDs, keeping a base ID for runtime fallback.
    pub(crate) fn nodeids(&self, module_nodeid: &str) -> Vec<String> {
        let base = self.base_nodeid(module_nodeid);
        match &self.cases_expansion {
            CasesExpansion::NotDecorated | CasesExpansion::CannotExpand(_) => vec![base],
            CasesExpansion::Expanded(cases) => {
                cases.iter().map(|id| format!("{base}[{id}]")).collect()
            }
        }
    }
}

pub(crate) fn require_pytest_collection(tests: &mut [TestInfo], reason: &str) {
    for test in tests {
        test.cases_expansion =
            CasesExpansion::CannotExpand(CannotExpandReason::UnsupportedExpression(reason.into()));
    }
}

/// Configuration for test discovery
#[derive(Debug, Clone)]
pub struct TestDiscoveryConfig {
    pub python_classes: Vec<NamePattern>,
    pub python_functions: Vec<NamePattern>,
}

impl Default for TestDiscoveryConfig {
    fn default() -> Self {
        Self {
            python_classes: vec!["Test*".into()],
            python_functions: vec!["test*".into()],
        }
    }
}

impl TestDiscoveryConfig {
    /// Returns `true` if `name` matches any configured test function pattern.
    pub fn is_test_function(&self, name: &str) -> bool {
        self.python_functions
            .iter()
            .any(|pattern| pattern.matches_prefix_or_glob(name))
    }

    /// Returns `true` if `name` matches any configured test class pattern.
    pub fn is_test_class(&self, name: &str) -> bool {
        self.python_classes
            .iter()
            .any(|pattern| pattern.matches_prefix_or_glob(name))
    }
}

/// Discover tests with cross-module inheritance support
pub fn discover_tests_with_inheritance(
    path: &Path,
    source: &str,
    config: &TestDiscoveryConfig,
    root_path: &Path,
) -> CollectionResult<(Vec<TestInfo>, Vec<CollectionWarning>)> {
    let module = DiscoveryCache::default().discover_tests(path, source, config, root_path)?;
    Ok((module.tests, module.warnings))
}

/// What discovery finds in one module
pub(crate) struct DiscoveredModule {
    pub(crate) tests: Vec<TestInfo>,
    pub(crate) warnings: Vec<CollectionWarning>,
    /// Whether the module can skip itself while it is imported
    pub(crate) can_skip: bool,
}

/// Cache only within a collection run so later runs observe changed conftests.
#[derive(Default)]
pub(crate) struct DiscoveryCache {
    conftests: HashMap<PathBuf, bool>,
}

impl DiscoveryCache {
    pub(crate) fn discover_tests(
        &mut self,
        path: &Path,
        source: &str,
        config: &TestDiscoveryConfig,
        root_path: &Path,
    ) -> CollectionResult<DiscoveredModule> {
        let discovery = SemanticTestDiscovery::new(config, path, ModuleResolver::new(root_path));
        let mut module = discovery.discover_tests(source, &path_to_module_path(path, root_path))?;
        for directory in path
            .ancestors()
            .skip(1)
            .take_while(|directory| directory.starts_with(root_path))
        {
            if self.requires_runtime(directory)? {
                require_pytest_collection(
                    &mut module.tests,
                    "runtime parametrization in conftest.py",
                );
                break;
            }
        }
        Ok(module)
    }

    fn requires_runtime(&mut self, directory: &Path) -> CollectionResult<bool> {
        if let Some(&runtime) = self.conftests.get(directory) {
            return Ok(runtime);
        }
        let conftest = directory.join("conftest.py");
        let runtime = if conftest.is_file() {
            let source = std::fs::read_to_string(&conftest)?;
            let parsed = parse_module(&source).map_err(|error| {
                CollectionError::ParseError(format!(
                    "Failed to parse {}: {error}",
                    conftest.display()
                ))
            })?;
            ConstantResolver::from_module(&parsed.into_syntax()).has_runtime_parameters()
        } else {
            false
        };
        self.conftests.insert(directory.to_path_buf(), runtime);
        Ok(runtime)
    }
}

/// Convert a file path to a module path
fn path_to_module_path(file_path: &Path, root_path: &Path) -> Vec<String> {
    let relative = file_path.strip_prefix(root_path).unwrap_or(file_path);
    let last_component = relative.components().next_back();

    let mut parts = Vec::new();

    for component in relative.components() {
        if let std::path::Component::Normal(name) = component {
            let name_str = name.to_string_lossy();

            // Strip .py extension from the last component
            if Some(component) == last_component {
                if name_str != "__init__.py" {
                    parts.push(
                        name_str
                            .strip_suffix(".py")
                            .unwrap_or(&name_str)
                            .to_string(),
                    );
                }
            } else {
                parts.push(name_str.to_string());
            }
        }
    }

    parts
}
