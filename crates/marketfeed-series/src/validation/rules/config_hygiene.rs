use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a configured track declares zero contributing sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error("track declares no contributing sources")]
pub struct EmptySourcesDiagnostic;

/// Checks whether a configured track declares at least one contributing source.
#[must_use]
pub(crate) const fn check_track_sources_non_empty(
    source_count: usize,
) -> Option<EmptySourcesDiagnostic> {
    if source_count == 0 {
        Some(EmptySourcesDiagnostic)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn check_track_sources_flags_empty_and_accepts_non_empty() {
        assert_that!(
            check_track_sources_non_empty(0),
            some(eq(EmptySourcesDiagnostic))
        );
        assert_that!(check_track_sources_non_empty(1), none());
    }
}
