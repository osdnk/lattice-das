pub mod ring_encode;
pub mod rs_encode;
pub mod weights;

pub(crate) fn num_threads() -> usize {
    if cfg!(feature = "parallel") {
        std::thread::available_parallelism().map_or(8, |n| n.get())
    } else {
        1
    }
}

/// The tasks' results in order: one scoped thread each, or inline without `parallel`.
pub(crate) fn run_all<T: Send>(tasks: impl IntoIterator<Item = impl FnOnce() -> T + Send>) -> Vec<T> {
    if !cfg!(feature = "parallel") {
        return tasks.into_iter().map(|t| t()).collect();
    }
    std::thread::scope(|s| {
        let handles: Vec<_> = tasks.into_iter().map(|t| s.spawn(t)).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    })
}
