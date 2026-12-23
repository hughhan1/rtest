//! Name patterns from pytest's `python_*` options.

use std::path::{is_separator, Path, PathBuf, MAIN_SEPARATOR_STR};

/// A configured pattern, compiled once because it is matched against every collected name.
#[derive(Debug, Clone)]
pub struct NamePattern {
    text: String,
    glob: Option<glob::Pattern>,
}

impl From<&str> for NamePattern {
    fn from(text: &str) -> Self {
        // Python's fnmatch gives repeated stars no special meaning, but the glob crate rejects them.
        let mut glob = text.to_string();
        while glob.contains("**") {
            glob = glob.replace("**", "*");
        }
        Self {
            text: text.to_string(),
            glob: glob::Pattern::new(&glob).ok(),
        }
    }
}

impl NamePattern {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Match the file name, or the end of the path if the pattern has a separator, the rule for
    /// `python_files` (pytest's `fnmatch_ex`).
    pub fn matches_path(&self, path: &Path) -> bool {
        if self.text.contains(is_separator) {
            let pattern = self.text.replace('/', MAIN_SEPARATOR_STR);
            let anywhere = Path::new("*").join(pattern);
            Self::from(&*anywhere.to_string_lossy()).matches(&path.to_string_lossy())
        } else {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| self.matches(name))
        }
    }

    /// Match the whole name, the rule for `norecursedirs`.
    pub fn matches(&self, name: &str) -> bool {
        self.glob
            .as_ref()
            .map_or(self.text == name, |glob| glob.matches(name))
    }

    /// Match a prefix or the whole name, the rule for `python_classes` and `python_functions`
    /// (pytest's `PyCollector._matches_prefix_or_glob_option`).
    pub fn matches_prefix_or_glob(&self, name: &str) -> bool {
        name.starts_with(&self.text) || self.matches(name)
    }
}

/// The existing paths that `pattern` names below `root`, by the rules of Python's `glob`.
pub fn expand_glob(root: &Path, pattern: &str) -> Vec<PathBuf> {
    Path::new(pattern)
        .components()
        .fold(vec![root.to_path_buf()], |paths, component| {
            let name = component.as_os_str().to_string_lossy();
            let expand = |path: PathBuf| match name.as_ref() {
                "**" => directories_below(path),
                name if name.contains(['*', '?', '[']) => {
                    let pattern = NamePattern::from(name);
                    visible_entries(&path, name.starts_with('.'))
                        .filter(|(name, _)| pattern.matches(name))
                        .map(|(_, path)| path)
                        .collect()
                }
                _ => vec![path.join(component)],
            };
            paths.into_iter().flat_map(expand).collect()
        })
        .into_iter()
        .filter(|path| path.exists())
        .collect()
}

/// A directory and all directories below it that are not hidden. Links are skipped, because they can form cycles.
fn directories_below(directory: PathBuf) -> Vec<PathBuf> {
    let below: Vec<_> = visible_entries(&directory, false)
        .filter(|(_, path)| path.is_dir() && !path.is_symlink())
        .flat_map(|(_, path)| directories_below(path))
        .collect();
    std::iter::once(directory).chain(below).collect()
}

/// Names and paths in a directory, in name order, without names that are not UTF-8.
fn visible_entries(directory: &Path, hidden: bool) -> impl Iterator<Item = (String, PathBuf)> {
    let mut entries: Vec<_> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(name, _)| hidden || !name.starts_with('.'))
        .collect();
    entries.sort();
    entries.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_class_and_function_options_match_prefixes() {
        for (pattern, name, whole_name, prefix_or_glob) in [
            ("test_*.py", "test_a.py", true, true),
            ("test_*.py", "a_test.py", false, false),
            ("*Test*", "MyTestCase", true, true),
            ("check_?", "check_ab", false, false),
            ("[ab]_*", "b_name", true, true),
            ("it_", "it_works", false, true),
            ("it_", "exit_works", false, false),
            ("odd[", "odd[", true, true),
            ("test**", "test_a", true, true),
        ] {
            let compiled = NamePattern::from(pattern);
            assert_eq!(compiled.matches(name), whole_name, "{pattern} on {name}");
            assert_eq!(
                compiled.matches_prefix_or_glob(name),
                prefix_or_glob,
                "{pattern} on {name}"
            );
        }
    }

    #[test]
    fn globs_expand_like_python() {
        let directory = tempfile::TempDir::new().expect("temporary directory");
        let root = directory.path().join(".root[1]");
        for path in ["a/tests/unit", "b/tests", "b/.cache/tests", ".c/tests"] {
            std::fs::create_dir_all(root.join(path)).expect("directory");
        }
        for (pattern, expected) in [
            ("a", vec!["a"]),
            ("missing", vec![]),
            ("*/tests", vec!["a/tests", "b/tests"]),
            ("[!a]/tests", vec!["b/tests"]),
            (".*/tests", vec![".c/tests"]),
            ("**/tests", vec!["a/tests", "b/tests"]),
            ("a/**", vec!["a", "a/tests", "a/tests/unit"]),
        ] {
            let expected: Vec<_> = expected.iter().map(|path| root.join(path)).collect();
            assert_eq!(expand_glob(&root, pattern), expected, "{pattern}");
        }
    }

    #[test]
    fn patterns_with_a_separator_match_the_end_of_the_path() {
        let path = Path::new("project").join("tests").join("test_a.py");
        for (pattern, expected) in [
            ("test_*.py", true),
            ("tests", false),
            ("tests/*.py", true),
            ("project/*.py", true),
            ("other/*.py", false),
        ] {
            assert_eq!(
                NamePattern::from(pattern).matches_path(&Path::new("/work").join(&path)),
                expected,
                "{pattern}"
            );
        }
    }
}
