//! Observe the backend cache lookup for one synchronous pipeline creation.
use core::cell::Cell;

std::thread_local! {
    static RESULT: Cell<Option<Option<bool>>> = const { Cell::new(None) };
}

/// The cache hit bit, if the backend supplied a valid observation.
pub fn observe<T>(create: impl FnOnce() -> T) -> (T, Option<bool>) {
    struct Restore(Option<Option<bool>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RESULT.set(self.0);
        }
    }
    let _restore = Restore(RESULT.replace(Some(None)));
    let result = create();
    (result, RESULT.get().flatten())
}

pub(crate) fn active() -> bool {
    RESULT.get().is_some()
}

pub(crate) fn record(hit: bool) {
    if active() {
        RESULT.set(Some(Some(hit)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_missing_feedback_from_confirmed_misses_and_hits() {
        assert_eq!(observe(|| {}).1, None);
        assert_eq!(observe(|| record(false)).1, Some(false));
        assert_eq!(observe(|| record(true)).1, Some(true));
        assert!(!active());
    }
}
