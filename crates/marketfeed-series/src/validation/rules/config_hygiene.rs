use crate::config::SourceMode;
use crate::validation::RuleDiagnostic;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a configured track declares zero active (non-`skip`) sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error("track declares no active sources")]
pub struct EmptySourcesDiagnostic;

/// Diagnostic emitted when a track's first active source uses `validate` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error("first active source uses `validate` mode")]
pub struct NonContributingFirstSourceDiagnostic;

/// Inspects an iterator of configured [`SourceMode`]s for configuration hygiene issues.
pub(crate) fn check_track_source_modes(
    modes: impl IntoIterator<Item = SourceMode>,
) -> Option<RuleDiagnostic> {
    let mut active = modes.into_iter().filter(|&mode| mode != SourceMode::Skip);
    match active.next() {
        None => Some(EmptySourcesDiagnostic.into()),
        Some(SourceMode::Validate) => Some(NonContributingFirstSourceDiagnostic.into()),
        Some(SourceMode::Amend | SourceMode::Overwrite | SourceMode::Skip) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn check_source_modes_flags_empty_and_validate_first() {
        assert_that!(
            check_track_source_modes([SourceMode::Skip]),
            some(pat!(RuleDiagnostic::EmptySources(_)))
        );
        assert_that!(
            check_track_source_modes([SourceMode::Skip, SourceMode::Validate, SourceMode::Amend]),
            some(pat!(RuleDiagnostic::NonContributingFirstSource(_)))
        );
        assert_that!(
            check_track_source_modes([SourceMode::Amend, SourceMode::Validate]),
            none()
        );
    }
}
