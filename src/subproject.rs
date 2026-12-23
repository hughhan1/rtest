//! Subproject detection and test grouping functionality.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Split a node ID into its file path and suffix, preserving the `::` separator.
pub(crate) fn split_test_node(node: &str) -> (&str, &str) {
    node.split_at(node.find("::").unwrap_or(node.len()))
}

/// Group tests into nonempty subprojects with paths relative to each working directory.
///
/// The map is ordered because callers run the groups in turn and return the last nonzero exit code.
pub fn group_tests_by_subproject(
    rootpath: &Path,
    test_nodes: Vec<String>,
) -> BTreeMap<PathBuf, Vec<String>> {
    let mut groups: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let mut subproject_roots: HashSet<PathBuf> = HashSet::new();

    for test_node in test_nodes {
        let subproject_root = find_subproject_root(rootpath, &test_node);
        let is_subproject = subproject_root != *rootpath;

        if is_subproject {
            subproject_roots.insert(subproject_root.clone());
        }

        groups.entry(subproject_root).or_default().push(test_node);
    }

    if let Some(root_tests) = groups.get_mut(rootpath) {
        root_tests.retain(|test_node| {
            let (file_path, _) = split_test_node(test_node);
            let test_path = rootpath.join(file_path);

            !subproject_roots
                .iter()
                .any(|subproject| test_path.starts_with(subproject))
        });
    }

    groups.retain(|directory, tests| {
        if directory != rootpath {
            *tests = make_test_paths_relative(tests, rootpath, directory);
        }
        !tests.is_empty()
    });
    groups
}

fn find_subproject_root(rootpath: &Path, test_node: &str) -> PathBuf {
    let (file_path, _) = split_test_node(test_node);
    let test_path = rootpath.join(file_path);

    // Ensure the test path is within the root path
    let test_path = match test_path.canonicalize() {
        Ok(path) if path.starts_with(rootpath) => path,
        _ => return rootpath.to_path_buf(),
    };

    test_path
        .ancestors()
        .skip(1)
        .take_while(|current| current.starts_with(rootpath) && *current != rootpath)
        .find(|current| current.join("pyproject.toml").exists())
        .unwrap_or(rootpath)
        .to_path_buf()
}

pub fn make_test_paths_relative(
    test_nodes: &[String],
    old_base: &Path,
    new_base: &Path,
) -> Vec<String> {
    test_nodes
        .iter()
        .map(|node| {
            let (file_path, suffix) = split_test_node(node);

            let absolute_path = old_base.join(file_path);
            match absolute_path.strip_prefix(new_base) {
                Ok(relative_path) => format!("{}{suffix}", relative_path.display()),
                Err(_) => node.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_nonempty_projects_in_path_order_with_relative_paths() {
        let project = tempfile::tempdir().expect("temporary project");
        let root = project.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("test_root.py"), "").expect("root test");
        for name in ["nested", "beta", "gamma", "alpha"] {
            let directory = root.join(name);
            std::fs::create_dir(&directory).expect("nested project");
            for file in ["pyproject.toml", "test_child.py"] {
                std::fs::write(directory.join(file), "").expect("project file");
            }
        }
        std::fs::create_dir(root.join("alpha/tests")).expect("tests directory");
        std::fs::write(root.join("alpha/tests/test_deep.py"), "").expect("deep test");
        let groups = group_tests_by_subproject(
            &root,
            vec![
                "nested/test_child.py::TestChild::test_method[x::y]".into(),
                "beta/test_child.py::test_beta".into(),
                "test_root.py::test_root".into(),
                "gamma/test_child.py::test_gamma".into(),
                "alpha/tests/test_deep.py::test_alpha".into(),
                // Existing behavior excludes unresolved nodes under a discovered subproject.
                "nested/test_missing.py::test_missing".into(),
            ],
        );
        let deep = Path::new("tests").join("test_deep.py");
        let alpha = format!("{}::test_alpha", deep.display());
        let expected = [
            ("", "test_root.py::test_root"),
            ("alpha", alpha.as_str()),
            ("beta", "test_child.py::test_beta"),
            ("gamma", "test_child.py::test_gamma"),
            ("nested", "test_child.py::TestChild::test_method[x::y]"),
        ]
        .map(|(directory, test)| (root.join(directory), vec![test.to_string()]));
        assert_eq!(groups.into_iter().collect::<Vec<_>>(), expected);
        assert!(group_tests_by_subproject(&root, vec![]).is_empty());
    }
}
