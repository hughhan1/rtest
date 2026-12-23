//! Collection node implementations.

use super::error::{CollectionError, CollectionResult, CollectionWarning};
use super::types::{CollectionBranch, CollectionNode};
use crate::config::{read_pytest_config, PytestConfig};
use crate::python_discovery::{
    format_cannot_expand_warning,
    pattern::{expand_glob, NamePattern},
    CasesExpansion, DiscoveryCache,
};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Root of the collection tree
#[derive(Debug)]
pub struct Session {
    pub rootpath: PathBuf,
    config: PytestConfig,
}

impl Session {
    pub fn new(rootpath: PathBuf, args: &[String]) -> Self {
        Self {
            config: read_pytest_config(&rootpath, args),
            rootpath,
        }
    }

    pub fn perform_collect(&self, args: &[String]) -> CollectionResult<Vec<CollectionNode>> {
        let paths: Vec<PathBuf> = if !args.is_empty() {
            let resolved: Vec<PathBuf> = args.iter().map(|arg| self.rootpath.join(arg)).collect();
            if let Some(missing) = resolved.iter().find(|path| !path.exists()) {
                return Err(CollectionError::FileNotFound(missing.clone()));
            }
            resolved
        } else {
            let testpaths = self.expand_testpaths();
            if testpaths.is_empty() {
                vec![self.rootpath.clone()]
            } else {
                testpaths
            }
        };

        Ok(paths
            .iter()
            .filter_map(|path| self.collect_path(path))
            .collect())
    }

    /// The existing paths that `testpaths` names. Like pytest, callers search the root if there are none.
    fn expand_testpaths(&self) -> Vec<PathBuf> {
        self.config
            .testpaths
            .iter()
            .flat_map(|entry| expand_glob(&self.rootpath, entry))
            .collect()
    }

    fn collect_path(&self, path: &Path) -> Option<CollectionNode> {
        if self.should_ignore_path(path) {
            return None;
        }
        let branch = if path.is_dir() {
            CollectionBranch::Directory(path.to_path_buf())
        } else if path.is_file() && self.is_python_file(path) {
            CollectionBranch::Module(path.to_path_buf())
        } else {
            return None;
        };
        Some(CollectionNode::Branch(branch))
    }

    fn should_ignore_path(&self, path: &Path) -> bool {
        path.file_name() == Some(OsStr::new("__pycache__"))
            || path.is_dir() && matches_any(&self.config.norecursedirs, path)
    }

    fn is_python_file(&self, path: &Path) -> bool {
        path.extension().is_some_and(|extension| extension == "py")
            && matches_any(&self.config.python_files, path)
    }
}

fn matches_any(patterns: &[NamePattern], path: &Path) -> bool {
    patterns.iter().any(|pattern| pattern.matches_path(path))
}

impl CollectionBranch {
    fn path(&self) -> &Path {
        match self {
            Self::Directory(path) | Self::Module(path) => path,
        }
    }

    pub(crate) fn nodeid(&self, session: &Session) -> String {
        let path = self.path();
        path.strip_prefix(&session.rootpath)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    pub(crate) fn collect(
        &self,
        session: &Session,
        discovery: &mut DiscoveryCache,
    ) -> CollectionResult<(Vec<CollectionNode>, Vec<CollectionWarning>)> {
        match self {
            Self::Directory(path) => Self::collect_directory(path, session),
            Self::Module(path) => self.collect_module(path, session, discovery),
        }
    }

    fn collect_directory(
        path: &Path,
        session: &Session,
    ) -> CollectionResult<(Vec<CollectionNode>, Vec<CollectionWarning>)> {
        let read_dir_result = std::fs::read_dir(path);
        let dir_entries = match read_dir_result {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                return Ok((vec![], vec![]));
            }
            Err(err) => return Err(err.into()),
        };

        // Process entries, filtering out unnecessary Vec allocations
        let mut items = Vec::new();

        for entry_result in dir_entries {
            let entry = match entry_result {
                Ok(entry) => entry,
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => continue,
                Err(err) => return Err(err.into()),
            };

            items.extend(session.collect_path(&entry.path()));
        }

        Ok((items, vec![]))
    }

    fn collect_module(
        &self,
        path: &Path,
        session: &Session,
        discovery: &mut DiscoveryCache,
    ) -> CollectionResult<(Vec<CollectionNode>, Vec<CollectionWarning>)> {
        let nodeid = self.nodeid(session);
        // Read the Python file
        let source = std::fs::read_to_string(path)?;

        // Use the session's root path for module resolution
        let root_path = &session.rootpath;

        let (tests, discovery_warnings) =
            discovery.discover_tests(path, &source, &session.config.discovery, root_path)?;

        let mut all_warnings: Vec<CollectionWarning> = discovery_warnings;

        let nodes: Vec<CollectionNode> = tests
            .into_iter()
            .flat_map(|test| {
                if let CasesExpansion::CannotExpand(reason) = &test.cases_expansion {
                    let nodeid = test.base_nodeid(&nodeid);
                    let warning_str = format_cannot_expand_warning(&nodeid, reason);
                    all_warnings.push(CollectionWarning {
                        file_path: path.to_string_lossy().into_owned(),
                        line: 0,
                        message: warning_str,
                        cannot_expand_nodeid: Some(nodeid),
                    });
                }
                test.nodeids(&nodeid)
            })
            .map(CollectionNode::Test)
            .collect();

        Ok((nodes, all_warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_perform_collect_explicit_nonexistent_path_returns_error() {
        let temp_dir = tempfile::tempdir().expect("failed to create temp dir");
        let root = temp_dir.path().canonicalize().expect("canonicalize");

        let args = ["nonexistent.py".to_string()];
        let session = Session::new(root, &args);

        // Explicit args with non-existent path should return Err (FileNotFound)
        let result = session.perform_collect(&args);
        assert!(matches!(result, Err(CollectionError::FileNotFound(_))));
    }
}
