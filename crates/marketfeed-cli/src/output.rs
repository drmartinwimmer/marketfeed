use crate::error::CliError;
use serde::Serialize;

/// Serializes `value` as pretty-printed or compact single-line JSON.
pub(crate) fn encode_json<T: Serialize>(value: &T, compact: bool) -> Result<String, CliError> {
    if compact {
        Ok(serde_json::to_string(value)?)
    } else {
        Ok(serde_json::to_string_pretty(value)?)
    }
}
