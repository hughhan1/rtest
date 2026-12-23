//! Subproject detection and test grouping functionality.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Split a node ID into its file path and suffix, preserving the `::` separator.
pub(crate) fn split_test_node(node: &str) -> (&str, &str) {
    node.split_at(node.find("::").unwrap_or(node.len()))
}

/// Group tests by subproject, with node IDs relative to each group's working directory.
///
/// The map is ordered because callers run the groups in turn and return the last nonzero exit code.
pub fn group_tests_by_subproject(
    rootpath: &Path,
    test_nodes: Vec<String>,
) -> BTreeMap<PathBuf, Vec<String>> {
    let mut groups: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for node in test_nodes {
        let (file, suffix) = split_test_node(&node);
        let path = rootpath.join(file);
        let directory = path
            .ancestors()
            .skip(1)
            .take_while(|directory| directory.starts_with(rootpath) && *directory != rootpath)
            .find(|directory| directory.join("pyproject.toml").exists())
            // A path such as `../other/test_a.py` leaves the root.
            .filter(|directory| {
                !directory
                    .components()
                    .any(|part| part == Component::ParentDir)
            })
            .unwrap_or(rootpath);
        let node = match path.strip_prefix(directory) {
            Ok(file) => format!("{}{suffix}", file.display()),
            Err(_) => node,
        };
        groups
            .entry(directory.to_path_buf())
            .or_default()
            .push(node);
    }
    groups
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
    #[cfg(unix)]
    #[test]
    fn symlinked_tests_belong_to_the_project_that_contains_the_link() {
        let directory = tempfile::tempdir().expect("temporary project");
        let root = directory.path().join("root");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).expect("nested project");
        std::fs::write(nested.join("pyproject.toml"), "").expect("project file");
        let shared = directory.path().join("test_shared.py");
        std::fs::write(&shared, "").expect("shared test");
        for (target, link) in [(&shared, "nested/test_shared.py"), (&nested, "linked")] {
            std::os::unix::fs::symlink(target, root.join(link)).expect("link");
        }
        let nodes = [
            "linked/test_shared.py::test_a",
            "nested/test_shared.py::test_a",
        ];
        assert_eq!(
            group_tests_by_subproject(&root, nodes.map(String::from).into()),
            ["linked", "nested"]
                .map(|name| (root.join(name), vec!["test_shared.py::test_a".to_string()]))
                .into()
        );
    }
}
