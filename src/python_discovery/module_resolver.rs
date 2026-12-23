//! Module resolver for Python imports.
//!
//! This module provides functionality to resolve Python module imports
//! to actual file paths and load their contents.

use crate::collection::error::{CollectionError, CollectionResult};
use ruff_python_ast::ModModule;
use ruff_python_parser::parse_module;
use std::path::{Path, PathBuf};

/// Information about a parsed Python module
pub(crate) struct ParsedModule {
    pub(crate) path: PathBuf,
    pub(crate) module: ModModule,
}

/// Resolves Python module imports to file paths and loads modules
#[derive(Clone)]
pub(crate) struct ModuleResolver {
    /// Search paths for module resolution
    search_paths: Vec<PathBuf>,
}

impl ModuleResolver {
    pub(crate) fn new(project_root: &Path) -> Self {
        let mut search_paths = Vec::new();

        // Add PYTHONPATH from environment first (takes precedence)
        search_paths.extend(get_pythonpath_from_env());

        // Then add the project root
        search_paths.push(project_root.to_path_buf());

        Self { search_paths }
    }

    /// Load an owned AST so callers can drop it after caching their extracted metadata.
    /// Callers track loaded modules; retaining another cache here duplicates that state.
    /// Returns None when no search path contains the module.
    pub(crate) fn resolve_and_load(
        &self,
        module_path: &[String],
    ) -> CollectionResult<Option<ParsedModule>> {
        let Some(path) = self.resolve(module_path) else {
            return Ok(None);
        };
        let source = std::fs::read_to_string(&path)?;
        let parsed = parse_module(&source).map_err(|e| {
            CollectionError::ParseError(format!("Failed to parse {}: {:?}", path.display(), e))
        })?;

        Ok(Some(ParsedModule {
            path,
            module: parsed.into_syntax(),
        }))
    }

    /// Resolve module using search paths
    fn resolve(&self, module_path: &[String]) -> Option<PathBuf> {
        // `from . import name` in a top-level module names no module.
        if module_path.is_empty() {
            return None;
        }

        self.search_paths
            .iter()
            .flat_map(|root| {
                let base = root.join(module_path.iter().collect::<PathBuf>());
                [base.join("__init__.py"), base.with_extension("py")]
            })
            .find(|path| std::fs::metadata(path).is_ok())
    }
}

/// Resolve a relative import to an absolute module path.
///
/// `relative_level` is 0 for absolute imports, 1 for `.`, 2 for `..`, etc.
pub(crate) fn resolve_relative_import(
    current_module_path: &[String],
    relative_level: usize,
    module_parts: &[String],
) -> Option<Vec<String>> {
    if relative_level == 0 {
        return Some(module_parts.to_vec());
    }
    if current_module_path.len() < relative_level {
        return None;
    }
    let mut result = current_module_path[..current_module_path.len() - relative_level].to_vec();
    result.extend_from_slice(module_parts);
    Some(result)
}

/// Get PYTHONPATH environment variable as search paths
fn get_pythonpath_from_env() -> Vec<PathBuf> {
    std::env::var("PYTHONPATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}
