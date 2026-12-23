use crate::subproject::split_test_node;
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
            Self::LoadFile => distribute_by_key(tests, num_workers, |test| split_test_node(test).0),
            Self::No => distribute_round_robin(tests, NonZeroUsize::MIN),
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
    key: impl Fn(&str) -> &str,
) -> Vec<Vec<String>> {
    // A single worker preserves input order rather than sorting by group key.
    if num_workers == NonZeroUsize::MIN {
        return distribute_round_robin(tests, num_workers);
    }

    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for test in tests {
        groups.entry(key(&test).into()).or_default().push(test);
    }

    distribute_round_robin(groups.into_values().collect(), num_workers)
        .into_iter()
        .map(|groups| groups.into_iter().flatten().collect())
        .collect()
}

/// The class of a method, `file.py::TestClass`, or the file of a function.
fn extract_scope(test: &str) -> &str {
    let end = test.match_indices("::").take(2).last();
    end.map_or(test, |(end, _)| &test[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mode, worker count, tests, expected batches
    type Case<'a> = (DistributionMode, usize, &'a [&'a str], &'a [&'a [&'a str]]);

    #[test]
    fn distributes_tests_into_nonempty_batches() {
        let scoped: &[&str] = &[
            "b.py::test_function",
            "a.py::TestClass::test_one",
            "b.py::TestClass::test_one",
            "a.py::TestClass::test_two",
            "c.py::test_function",
            "a.py::test_function",
        ];
        let five: &[&str] = &["1", "2", "3", "4", "5"];
        let cases: &[Case] = &[
            (DistributionMode::Load, 4, &[], &[]),
            (DistributionMode::Load, 1, five, &[five]),
            (
                DistributionMode::Load,
                3,
                five,
                &[&["1", "4"], &["2", "5"], &["3"]],
            ),
            (DistributionMode::Load, 5, &["1", "2"], &[&["1"], &["2"]]),
            (
                DistributionMode::WorkSteal,
                3,
                five,
                &[&["1", "4"], &["2", "5"], &["3"]],
            ),
            (DistributionMode::No, 3, &[], &[]),
            (DistributionMode::No, 5, five, &[five]),
            (
                DistributionMode::LoadScope,
                4,
                scoped,
                &[
                    &["a.py::test_function", "c.py::test_function"],
                    &["a.py::TestClass::test_one", "a.py::TestClass::test_two"],
                    &["b.py::test_function"],
                    &["b.py::TestClass::test_one"],
                ],
            ),
            (
                DistributionMode::LoadFile,
                2,
                scoped,
                &[
                    &[
                        "a.py::TestClass::test_one",
                        "a.py::TestClass::test_two",
                        "a.py::test_function",
                        "c.py::test_function",
                    ],
                    &["b.py::test_function", "b.py::TestClass::test_one"],
                ],
            ),
            // One worker keeps the input order instead of sorting by group.
            (DistributionMode::LoadScope, 1, scoped, &[scoped]),
            (DistributionMode::LoadFile, 1, scoped, &[scoped]),
        ];
        for (mode, workers, tests, expected) in cases {
            let batches = mode.distribute_tests(
                tests.iter().map(ToString::to_string).collect(),
                NonZeroUsize::new(*workers).expect("positive"),
            );
            assert_eq!(&batches, expected, "{mode:?} with {workers} workers");
        }
    }
}
