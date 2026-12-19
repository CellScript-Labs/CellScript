//! A budget for the walks that follow chains of named types.
//!
//! Declaration checks, lowering, code generation and metadata each walk the
//! fields of a record recursively, and each of them starts a new walk for
//! every signature, statement or call site that names a record. The nesting
//! audit bounds one walk. This budget bounds every walk of one compile
//! together, so naming a wide record from many places cannot multiply the
//! work. A refused walk returns as if the record had no fields. Every scope
//! rejects the module once a walk was refused in it, so such an incomplete
//! result is never accepted.
//!
//! The count belongs to the thread because the walks are free functions and
//! methods of several unrelated owners. A budget exists only between
//! `Scope::start` and the scope's drop; walks outside every scope are not
//! counted.

use std::cell::Cell;

/// Most named types the walks of one module compile may follow. The largest
/// bundled example takes about 1.6 thousand steps and a reference graph at
/// every nesting limit about one million. A walk costs a microsecond or so a
/// step, so this also bounds the time they take.
pub const MAX_TYPE_WALK_STEPS: u64 = 2_000_000;

#[derive(Clone, Copy)]
struct Count {
    /// `None` while no scope is active.
    limit: Option<u64>,
    taken: u64,
    refused: bool,
}

const UNBOUNDED: Count = Count { limit: None, taken: 0, refused: false };

thread_local! {
    static COUNT: Cell<Count> = const { Cell::new(UNBOUNDED) };
}

#[cfg(test)]
thread_local! {
    /// A smaller limit for tests that must reach the refusal quickly.
    static TEST_LIMIT: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Runs `f` with a smaller walk budget, so that a test reaches the refusal
/// without walking the production budget.
#[cfg(test)]
pub(crate) fn with_test_limit<T>(limit: u64, f: impl FnOnce() -> T) -> T {
    TEST_LIMIT.with(|cell| cell.set(Some(limit)));
    let result = f();
    TEST_LIMIT.with(|cell| cell.set(None));
    result
}

pub(crate) struct Scope {
    parent_limit: Option<u64>,
}

impl Scope {
    /// Starts the budget of the walks on this thread, or joins the one a
    /// surrounding scope started. A scope opened inside another keeps the
    /// count, so one compile cannot spend the budget again in each phase.
    pub(crate) fn start(production_limit: u64) -> Self {
        #[cfg(not(test))]
        let limit = production_limit;
        #[cfg(test)]
        let limit = TEST_LIMIT.with(|cell| cell.get()).unwrap_or(production_limit);
        let parent_limit = COUNT.with(|cell| {
            let mut state = cell.get();
            let parent_limit = state.limit;
            match parent_limit {
                None => state = Count { limit: Some(limit), taken: 0, refused: false },
                Some(parent) if limit < parent => state.limit = Some(limit),
                Some(_) => {}
            }
            cell.set(state);
            parent_limit
        });
        Self { parent_limit }
    }

    /// Whether a walk was refused while this scope was active. Results computed
    /// after that are incomplete and must be rejected.
    pub(crate) fn refused(&self) -> bool {
        COUNT.with(|cell| cell.get().refused)
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        COUNT.with(|cell| {
            let mut state = cell.get();
            state.limit = self.parent_limit;
            cell.set(state);
        });
    }
}

/// Called by a walk before it follows the fields of a named type. `false`
/// tells the walk to stop.
pub(crate) fn step() -> bool {
    COUNT.with(|cell| {
        let mut state = cell.get();
        let Some(limit) = state.limit else { return true };
        if state.taken >= limit {
            state.refused = true;
            cell.set(state);
            return false;
        }
        state.taken += 1;
        cell.set(state);
        true
    })
}

/// The diagnostic of a scope in which a walk was refused.
pub(crate) fn refusal() -> crate::error::CompileError {
    crate::error::CompileError::without_span(format!(
        "named-type walks exceed the compiler limit of {MAX_TYPE_WALK_STEPS} steps in one module; \
         let fewer signatures, statements and call sites name records that hold many nested records by value"
    ))
}

#[cfg(test)]
mod tests {
    use super::{step, Scope, COUNT, MAX_TYPE_WALK_STEPS, UNBOUNDED};

    fn reset() {
        COUNT.with(|cell| cell.set(UNBOUNDED));
    }

    fn taken() -> u64 {
        COUNT.with(|cell| cell.get().taken)
    }

    #[test]
    fn walks_outside_a_scope_are_not_counted() {
        reset();
        for _ in 0..MAX_TYPE_WALK_STEPS + 1 {
            assert!(step());
        }
        assert_eq!(taken(), 0);
        assert!(!Scope::start(1).refused());
    }

    #[test]
    fn a_scope_refuses_the_first_step_past_its_limit() {
        reset();
        let scope = Scope::start(3);
        assert!(step() && step() && step());
        assert!(!scope.refused());
        assert!(!step());
        assert!(!step());
        assert!(scope.refused());
        assert_eq!(taken(), 3);
        drop(scope);
        assert!(step());
    }

    #[test]
    fn a_nested_scope_shares_the_count_and_keeps_the_smaller_limit() {
        reset();
        let outer = Scope::start(4);
        assert!(step());
        {
            let inner = Scope::start(2);
            assert!(step());
            assert!(!step());
            assert!(inner.refused());
        }
        // The outer scope keeps the count, the refusal and its own limit.
        assert!(outer.refused());
        assert!(step());
        assert!(step());
        assert!(!step());
    }

    #[test]
    fn a_wider_nested_scope_cannot_raise_the_limit() {
        reset();
        let outer = Scope::start(1);
        let inner = Scope::start(100);
        assert!(step());
        assert!(!step());
        assert!(inner.refused());
        drop(inner);
        assert!(!step());
        drop(outer);
        let next = Scope::start(5);
        assert!(step());
        assert!(!next.refused());
    }
}
