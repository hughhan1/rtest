use crate::cli::NumProcesses;
use std::num::NonZeroUsize;

pub fn determine_worker_count(
    num_processes: Option<NumProcesses>,
    max_processes: Option<NonZeroUsize>,
) -> NonZeroUsize {
    let desired = match num_processes {
        Some(NumProcesses::Auto) => {
            NonZeroUsize::new(num_cpus::get_physical()).unwrap_or(NonZeroUsize::MIN)
        }
        Some(NumProcesses::Logical) => {
            NonZeroUsize::new(num_cpus::get()).unwrap_or(NonZeroUsize::MIN)
        }
        Some(NumProcesses::Count(n)) => n,
        None => NonZeroUsize::MIN,
    };

    desired.min(max_processes.unwrap_or(desired))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_the_requested_workers() {
        let count = |value| NumProcesses::Count(NonZeroUsize::new(value).expect("positive"));
        for (requested, max, expected) in [
            (None, None, 1),
            (Some(count(8)), Some(4), 4),
            (Some(count(2)), Some(8), 2),
            (Some(NumProcesses::Auto), Some(1), 1),
            (Some(NumProcesses::Logical), Some(1), 1),
        ] {
            let workers = determine_worker_count(requested, max.and_then(NonZeroUsize::new));
            assert_eq!(workers.get(), expected, "{requested:?} capped at {max:?}");
        }
    }

    #[test]
    fn auto_counts_physical_cores_and_logical_counts_threads() {
        assert!(
            determine_worker_count(Some(NumProcesses::Auto), None)
                <= determine_worker_count(Some(NumProcesses::Logical), None)
        );
    }
}
