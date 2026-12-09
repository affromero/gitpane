use std::path::Path;

use super::{Action, BridgeError, Choice, add_choice, error};

pub(super) fn orca_choices(
    action: &Action,
    identity: &str,
    repo: &Path,
) -> Result<Vec<Choice>, BridgeError> {
    let values = crate::session::backends::orca::launcher_choices(&action.placement, repo)
        .map_err(|message| error("session_error", message))?;
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        add_choice(
            &mut result,
            identity,
            action,
            "orca",
            &value.identity,
            (value.id, value.label, value.placement),
        );
    }
    Ok(result)
}
