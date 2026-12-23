use std::collections::BTreeMap;
use std::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[value(rename_all = "lower")]
pub enum DistributionMode {
    Load,
    LoadScope,
    LoadFile,
    WorkSteal,
    No,
}

impl DistributionMode {
    /// Assign tests to nonempty batches for this distribution mode.
    pub fn distribute_tests(
        self,
        tests: Vec<String>,
        num_workers: NonZeroUsize,
    ) -> Vec<Vec<String>> {
        match self {
            // Work stealing currently uses static round-robin assignment.
            Self::Load | Self::WorkSteal => distribute_round_robin(tests, num_workers),
            Self::LoadScope => distribute_by_key(tests, num_workers, extract_scope),
            Self::LoadFile => distribute_by_key(tests, num_workers, extract_file),
            Self::No => {
                if tests.is_empty() {
                    vec![]
                } else {
                    vec![tests]
                }
            }
        }
    }
}

/// Distribute items in input order, returning only nonempty workers.
pub(crate) fn distribute_round_robin<T>(items: Vec<T>, num_workers: NonZeroUsize) -> Vec<Vec<T>> {
    let actual_workers = num_workers.get().min(items.len());
    let mut workers: Vec<Vec<T>> = (0..actual_workers).map(|_| Vec::new()).collect();
    for (worker, item) in (0..actual_workers).cycle().zip(items) {
        workers[worker].push(item);
    }
    workers
}

fn distribute_by_key(
    tests: Vec<String>,
    num_workers: NonZeroUsize,
    key_extractor: impl Fn(&str) -> String,
) -> Vec<Vec<String>> {
    // A single worker preserves input order rather than sorting by group key.
    if num_workers == NonZeroUsize::MIN {
        return distribute_round_robin(tests, num_workers);
    }

    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for test in tests {
        groups.entry(key_extractor(&test)).or_default().push(test);
    }

    distribute_round_robin(groups.into_values().collect(), num_workers)
        .into_iter()
        .map(|groups| groups.into_iter().flatten().collect())
        .collect()
}

fn extract_scope(test_path: &str) -> String {
    // Extract module/class scope from test path
    // Format: path/to/file.py::TestClass::test_method or path/to/file.py::test_function
    let parts: Vec<&str> = test_path.split("::").collect();
    match parts.len() {
        1 | 2 => parts[0].to_string(), // Just file path or File::function
        _ => format!("{}::{}", parts[0], parts[1]), // File::Class::method
    }
}

fn extract_file(test_path: &str) -> String {
    // Extract file path from test path
    // Format: path/to/file.py::TestClass::test_method or path/to/file.py::test_function
    crate::subproject::split_test_node(test_path).0.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_scheduler_empty_tests() {
        let scheduler = DistributionMode::Load;
        let result = scheduler.distribute_tests(vec![], NonZeroUsize::new(4).expect("positive"));
        assert!(result.is_empty());
    }

    #[test]
    fn test_load_scheduler_single_worker() {
        let scheduler = DistributionMode::Load;
        let tests = vec!["test1".into(), "test2".into(), "test3".into()];
        let result =
            scheduler.distribute_tests(tests.clone(), NonZeroUsize::new(1).expect("positive"));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0], tests);
    }

    #[test]
    fn test_load_scheduler_round_robin() {
        let scheduler = DistributionMode::Load;
        let tests = vec![
            "test1".into(),
            "test2".into(),
            "test3".into(),
            "test4".into(),
            "test5".into(),
        ];
        let result = scheduler.distribute_tests(tests, NonZeroUsize::new(3).expect("positive"));

        assert_eq!(result.len(), 3);
        assert_eq!(result[0], vec!["test1", "test4"]);
        assert_eq!(result[1], vec!["test2", "test5"]);
        assert_eq!(result[2], vec!["test3"]);
    }

    #[test]
    fn test_load_scheduler_more_workers_than_tests() {
        let scheduler = DistributionMode::Load;
        let tests = vec!["test1".into(), "test2".into()];
        let result = scheduler.distribute_tests(tests, NonZeroUsize::new(5).expect("positive"));

        assert_eq!(result.len(), 2); // Only non-empty workers
        assert_eq!(result[0], vec!["test1"]);
        assert_eq!(result[1], vec!["test2"]);
    }

    // LoadScope scheduler tests
    #[test]
    fn test_loadscope_scheduler_groups_by_scope() {
        let scheduler = DistributionMode::LoadScope;
        let tests = vec![
            "tests/test_file1.py::TestClass1::test_method1".into(),
            "tests/test_file1.py::TestClass1::test_method2".into(),
            "tests/test_file1.py::test_function1".into(),
            "tests/test_file2.py::TestClass2::test_method1".into(),
            "tests/test_file2.py::test_function2".into(),
        ];
        let result = scheduler.distribute_tests(tests, NonZeroUsize::new(4).expect("positive"));

        assert_eq!(
            result,
            vec![
                vec!["tests/test_file1.py::test_function1"],
                vec![
                    "tests/test_file1.py::TestClass1::test_method1",
                    "tests/test_file1.py::TestClass1::test_method2"
                ],
                vec!["tests/test_file2.py::test_function2"],
                vec!["tests/test_file2.py::TestClass2::test_method1"],
            ]
        );
    }

    #[test]
    fn grouped_modes_preserve_input_order_with_one_worker() {
        let tests = vec![
            "z_file.py::TestClass::test_method".into(),
            "a_file.py::test_function".into(),
        ];
        for mode in [DistributionMode::LoadScope, DistributionMode::LoadFile] {
            assert_eq!(
                mode.distribute_tests(tests.clone(), NonZeroUsize::MIN),
                vec![tests.clone()]
            );
        }
    }

    // LoadFile scheduler tests
    #[test]
    fn test_loadfile_scheduler_groups_by_file() {
        let scheduler = DistributionMode::LoadFile;
        let tests = vec![
            "tests/test_file3.py::test_function3".into(),
            "tests/test_file1.py::TestClass1::test_method1".into(),
            "tests/test_file2.py::TestClass2::test_method1".into(),
            "tests/test_file1.py::TestClass1::test_method2".into(),
            "tests/test_file2.py::test_function2".into(),
            "tests/test_file1.py::test_function1".into(),
        ];
        let result = scheduler.distribute_tests(tests, NonZeroUsize::new(2).expect("positive"));

        assert_eq!(
            result,
            vec![
                vec![
                    "tests/test_file1.py::TestClass1::test_method1",
                    "tests/test_file1.py::TestClass1::test_method2",
                    "tests/test_file1.py::test_function1",
                    "tests/test_file3.py::test_function3"
                ],
                vec![
                    "tests/test_file2.py::TestClass2::test_method1",
                    "tests/test_file2.py::test_function2"
                ],
            ]
        );
    }

    // WorkSteal scheduler tests
    #[test]
    fn test_worksteal_scheduler_round_robin() {
        let scheduler = DistributionMode::WorkSteal;
        let tests = vec![
            "test1".into(),
            "test2".into(),
            "test3".into(),
            "test4".into(),
            "test5".into(),
            "test6".into(),
        ];
        let result = scheduler.distribute_tests(tests, NonZeroUsize::new(3).expect("positive"));

        assert_eq!(result.len(), 3);
        // Round-robin: test1->worker0, test2->worker1, test3->worker2, test4->worker0, etc.
        assert_eq!(result[0], vec!["test1", "test4"]);
        assert_eq!(result[1], vec!["test2", "test5"]);
        assert_eq!(result[2], vec!["test3", "test6"]);
    }

    // No scheduler tests
    #[test]
    fn test_no_scheduler_single_group() {
        let scheduler = DistributionMode::No;
        let tests = vec!["test1".into(), "test2".into(), "test3".into()];
        let result =
            scheduler.distribute_tests(tests.clone(), NonZeroUsize::new(5).expect("positive"));

        assert_eq!(result.len(), 1);
        assert_eq!(result[0], tests);
    }

    #[test]
    fn test_no_scheduler_empty_tests() {
        let scheduler = DistributionMode::No;
        let result = scheduler.distribute_tests(vec![], NonZeroUsize::new(3).expect("positive"));
        assert!(result.is_empty());
    }
}
