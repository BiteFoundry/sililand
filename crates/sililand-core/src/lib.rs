pub mod bit;
pub mod io;
pub mod ir;
pub mod name;
pub mod pin_infer;

/// Threads one parallel load or encode may use, its caller included: one
/// fewer than the cores, at least 1 (serial on one or two cores) and at
/// most 4. A caller spawns `w - 1` scoped threads and does the last share
/// itself, and passes its budget down rather than asking again when nested.
#[doc(hidden)]
pub fn worker_budget() -> usize {
    budget(std::thread::available_parallelism().map_or(1, usize::from))
}

fn budget(cores: usize) -> usize {
    cores.saturating_sub(1).clamp(1, 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_budget_leaves_a_core_free_and_stays_within_one_to_four() {
        let got = [0, 1, 2, 3, 4, 5, 6, 64].map(budget);
        assert_eq!(got, [1, 1, 1, 2, 3, 4, 4, 4]);
        assert!((1..=4).contains(&worker_budget()));
    }
}
