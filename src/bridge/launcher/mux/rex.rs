use super::{Action, BridgeError, Choice, add_choice, error};

pub(super) fn rex_choices(action: &Action, identity: &str) -> Result<Vec<Choice>, BridgeError> {
    let values = crate::session::backends::rex::launcher_choices(&action.placement)
        .map_err(|message| error("session_error", message))?;
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        add_choice(
            &mut result,
            identity,
            action,
            "rex",
            &value.identity,
            (value.id, value.label, value.placement),
        );
    }
    Ok(result)
}
