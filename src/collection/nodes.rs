//! Walks the requested paths and collects the tests in each module.

use super::error::{CollectionError, CollectionResult, CollectionWarning};
use crate::config::PytestConfig;
use crate::python_discovery::{
    format_cannot_expand_warning,
    pattern::{expand_glob, NamePattern},
    CasesExpansion, DiscoveredModule, DiscoveryCache,
};
use crate::subproject::split_test_node;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Everything found while collecting the requested paths.
#[derive(Debug, Default)]
pub struct Collection {
    pub test_nodes: Vec<String>,
    /// Test modules in collection order, including those without statically visible tests.
    pub modules: Vec<PathBuf>,
    /// Node IDs of the modules that can skip themselves while they are imported
    pub(crate) skippable_modules: HashSet<String>,
    /// Node IDs of the modules or directories that failed, with the reason
    pub errors: Vec<(String, CollectionError)>,
    pub warnings: Vec<CollectionWarning>,
}

impl Collection {
    /// The arguments that select the tests in pytest. If a module skips itself, pytest does not know its
    /// node IDs and runs nothing at all, so the path of such a module stands for its tests.
    pub fn into_pytest_args(self) -> Vec<String> {
        let mut args: Vec<_> = self
            .test_nodes
            .into_iter()
            .map(|node| match split_test_node(&node).0 {
                module if self.skippable_modules.contains(module) => module.to_string(),
                _ => node,
            })
            .collect();
        args.dedup();
        args
    }
}

/// One collection run below a root directory
pub(crate) struct Session<'a> {
    rootpath: &'a Path,
    config: &'a PytestConfig,
    discovery: DiscoveryCache,
    visited: HashSet<PathBuf>,
    collection: Collection,
}

impl<'a> Session<'a> {
    pub(crate) fn new(rootpath: &'a Path, config: &'a PytestConfig) -> Self {
        Self {
            rootpath,
            config,
            discovery: DiscoveryCache::default(),
            visited: HashSet::new(),
            collection: Collection::default(),
        }
    }

    pub(crate) fn collect(mut self, args: &[String]) -> Result<Collection, PathBuf> {
        for path in self.initial_paths(args)? {
            self.collect_path(path);
        }
        Ok(self.collection)
    }

    fn initial_paths(&self, args: &[String]) -> Result<Vec<PathBuf>, PathBuf> {
        if !args.is_empty() {
            return args
                .iter()
                .map(|arg| self.rootpath.join(arg))
                .map(|path| if path.exists() { Ok(path) } else { Err(path) })
                .collect();
        }
        let testpaths = self.config.testpaths.iter();
        let mut paths: Vec<_> = testpaths
            .flat_map(|entry| expand_glob(self.rootpath, entry))
            .collect();
        // Like pytest, search the root if no test path exists.
        if paths.is_empty() {
            paths.push(self.rootpath.to_path_buf());
        }
        Ok(paths)
    }

    fn collect_path(&mut self, path: PathBuf) {
        let result = if path.is_dir() {
            self.collect_directory(&path)
        } else if path.extension().is_some_and(|extension| extension == "py")
            && path.is_file()
            && self.visited.insert(path.clone())
        {
            self.collect_module(&path)
        } else {
            return;
        };
        if let Err(error) = result {
            self.collection.errors.push((self.nodeid(&path), error));
        }
    }

    /// Whether the configured patterns let a directory walk enter this directory or module.
    fn is_selected(&self, path: &Path) -> bool {
        if path.is_dir() {
            path.file_name() != Some(OsStr::new("__pycache__"))
                && !matches_any(&self.config.norecursedirs, path)
        } else {
            matches_any(&self.config.python_files, path)
        }
    }

    /// Visit entries in name order, as pytest 8 and later do.
    fn collect_directory(&mut self, directory: &Path) -> CollectionResult<()> {
        let mut entries = Vec::new();
        for entry in skip_denied(std::fs::read_dir(directory))?
            .into_iter()
            .flatten()
        {
            entries.extend(skip_denied(entry)?.map(|entry| entry.path()));
        }
        entries.sort();
        for path in entries {
            if self.is_selected(&path) {
                self.collect_path(path);
            }
        }
        Ok(())
    }

    fn collect_module(&mut self, path: &Path) -> CollectionResult<()> {
        let source = std::fs::read_to_string(path)?;
        let DiscoveredModule {
            tests,
            warnings,
            can_skip,
        } = self
            .discovery
            .discover_tests(path, &source, &self.config.discovery, self.rootpath)?;
        self.collection.warnings.extend(warnings);
        // A file named on the command line, such as a conftest.py, may not be a test module.
        if !tests.is_empty() || matches_any(&self.config.python_files, path) {
            self.collection.modules.push(path.to_path_buf());
        }

        let module_nodeid = self.nodeid(path);
        if can_skip {
            self.collection
                .skippable_modules
                .insert(module_nodeid.clone());
        }
        for test in tests {
            if let CasesExpansion::CannotExpand(reason) = &test.cases_expansion {
                let nodeid = test.base_nodeid(&module_nodeid);
                self.collection.warnings.push(CollectionWarning {
                    file_path: path.to_string_lossy().into_owned(),
                    line: 0,
                    message: format_cannot_expand_warning(&nodeid, reason),
                    cannot_expand_nodeid: Some(nodeid),
                });
            }
            self.collection
                .test_nodes
                .extend(test.nodeids(&module_nodeid));
        }
        Ok(())
    }

    fn nodeid(&self, path: &Path) -> String {
        path.strip_prefix(self.rootpath)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }
}

fn matches_any(patterns: &[NamePattern], path: &Path) -> bool {
    patterns.iter().any(|pattern| pattern.matches_path(path))
}

/// Treat entries we may not read as absent; other I/O errors fail the directory.
fn skip_denied<T>(result: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Ok(None),
        result => result.map(Some),
    }
}
