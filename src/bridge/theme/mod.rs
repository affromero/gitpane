use ratatui::style::Color;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Component, Path};

use crate::config::{Config, ConfigEnv, RealEnv};
use crate::theme::{
    FileListTheme, GraphTheme, RepoListTheme, discover_all_theme_names_bounded, load_theme_bounded,
};

use super::BridgeError;

#[cfg(test)]
mod tests;

fn color(value: Color) -> Value {
    let name = match value {
        Color::Reset => return json!({"type": "reset"}),
        Color::Indexed(value) => return json!({"type": "indexed", "value": value}),
        Color::Rgb(red, green, blue) => {
            return json!({"type": "rgb", "red": red, "green": green, "blue": blue});
        }
        Color::Black => "black",
        Color::Red => "red",
        Color::Green => "green",
        Color::Yellow => "yellow",
        Color::Blue => "blue",
        Color::Magenta => "magenta",
        Color::Cyan => "cyan",
        Color::Gray => "gray",
        Color::DarkGray => "dark_gray",
        Color::LightRed => "light_red",
        Color::LightGreen => "light_green",
        Color::LightYellow => "light_yellow",
        Color::LightBlue => "light_blue",
        Color::LightMagenta => "light_magenta",
        Color::LightCyan => "light_cyan",
        Color::White => "white",
    };
    json!({"type": "ansi", "name": name})
}

fn color_list(values: &[Color]) -> Value {
    Value::Array(values.iter().copied().map(color).collect())
}

fn color_map(entries: &[(&str, Color)]) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::with_capacity(entries.len());
    for &(name, value) in entries {
        map.insert(name.to_owned(), color(value));
    }
    map
}

fn repo_list_section(theme: &RepoListTheme) -> Value {
    let RepoListTheme {
        git_op_marker,
        dirty_marker,
        branch,
        branch_default,
        ahead,
        behind,
        worktree_count,
        dirty_submodule,
        unpushed_submodule,
        fetch_failed,
        stash,
        file_count,
        repo_name,
        worktree_subtree_icon,
        worktree_subtree_branch,
        live,
        agent_working,
        agent_blocked,
        agent_done,
        agent_error,
        task_ready,
        task_in_progress,
        task_blocked,
        task_closed,
        border_focused,
        border_unfocused,
        selection_bg,
    } = *theme;
    Value::Object(color_map(&[
        ("git_op_marker", git_op_marker),
        ("dirty_marker", dirty_marker),
        ("branch", branch),
        ("branch_default", branch_default),
        ("ahead", ahead),
        ("behind", behind),
        ("worktree_count", worktree_count),
        ("dirty_submodule", dirty_submodule),
        ("unpushed_submodule", unpushed_submodule),
        ("fetch_failed", fetch_failed),
        ("stash", stash),
        ("file_count", file_count),
        ("repo_name", repo_name),
        ("worktree_subtree_icon", worktree_subtree_icon),
        ("worktree_subtree_branch", worktree_subtree_branch),
        ("live", live),
        ("agent_working", agent_working),
        ("agent_blocked", agent_blocked),
        ("agent_done", agent_done),
        ("agent_error", agent_error),
        ("task_ready", task_ready),
        ("task_in_progress", task_in_progress),
        ("task_blocked", task_blocked),
        ("task_closed", task_closed),
        ("border_focused", border_focused),
        ("border_unfocused", border_unfocused),
        ("selection_bg", selection_bg),
    ]))
}

fn file_list_section(theme: &FileListTheme) -> Value {
    let FileListTheme {
        border_focused,
        border_unfocused,
        empty_text,
        status_modified,
        status_added,
        status_deleted,
        status_renamed,
        status_untracked,
        status_conflicted,
        submodule_path,
        regular_path,
        selection_bg,
        diff_border,
        diff_added,
        diff_removed,
        diff_hunk,
        diff_meta,
        diff_context,
        submodule_bracket,
        submodule_unpushed,
        submodule_unreachable,
        submodule_branch,
        submodule_needs_merge,
        diff_scrollbar_thumb,
        diff_scrollbar_track,
    } = *theme;
    Value::Object(color_map(&[
        ("border_focused", border_focused),
        ("border_unfocused", border_unfocused),
        ("empty_text", empty_text),
        ("status_modified", status_modified),
        ("status_added", status_added),
        ("status_deleted", status_deleted),
        ("status_renamed", status_renamed),
        ("status_untracked", status_untracked),
        ("status_conflicted", status_conflicted),
        ("submodule_path", submodule_path),
        ("regular_path", regular_path),
        ("selection_bg", selection_bg),
        ("diff_border", diff_border),
        ("diff_added", diff_added),
        ("diff_removed", diff_removed),
        ("diff_hunk", diff_hunk),
        ("diff_meta", diff_meta),
        ("diff_context", diff_context),
        ("submodule_bracket", submodule_bracket),
        ("submodule_unpushed", submodule_unpushed),
        ("submodule_unreachable", submodule_unreachable),
        ("submodule_branch", submodule_branch),
        ("submodule_needs_merge", submodule_needs_merge),
        ("diff_scrollbar_thumb", diff_scrollbar_thumb),
        ("diff_scrollbar_track", diff_scrollbar_track),
    ]))
}

fn graph_section(theme: &GraphTheme) -> Value {
    let GraphTheme {
        border_focused,
        border_unfocused,
        loading,
        error_text,
        empty,
        dimmed,
        collapsed_message,
        commit_id,
        merge_message,
        commit_message,
        time,
        addition,
        deletion,
        selection_bg,
        commit_msg_border,
        commit_msg_text,
        commit_files_border,
        commit_files_empty,
        commit_files_status_modified,
        commit_files_status_added,
        commit_files_status_deleted,
        commit_files_status_renamed,
        commit_files_status_other,
        commit_files_path,
        commit_diff_border,
        commit_diff_added,
        commit_diff_removed,
        commit_diff_hunk,
        commit_diff_meta,
        commit_diff_context,
        commit_scrollbar_thumb,
        commit_scrollbar_track,
        search_overlay_fg,
        search_overlay_bg,
        lane_palette,
        author_palette,
        paren,
        head_marker,
        worktree_marker,
        tag_label,
        remote_label,
        local_branch_label,
        stash_label,
    } = theme;
    let mut map = color_map(&[
        ("border_focused", *border_focused),
        ("border_unfocused", *border_unfocused),
        ("loading", *loading),
        ("error_text", *error_text),
        ("empty", *empty),
        ("dimmed", *dimmed),
        ("collapsed_message", *collapsed_message),
        ("commit_id", *commit_id),
        ("merge_message", *merge_message),
        ("commit_message", *commit_message),
        ("time", *time),
        ("addition", *addition),
        ("deletion", *deletion),
        ("selection_bg", *selection_bg),
        ("commit_msg_border", *commit_msg_border),
        ("commit_msg_text", *commit_msg_text),
        ("commit_files_border", *commit_files_border),
        ("commit_files_empty", *commit_files_empty),
        (
            "commit_files_status_modified",
            *commit_files_status_modified,
        ),
        ("commit_files_status_added", *commit_files_status_added),
        ("commit_files_status_deleted", *commit_files_status_deleted),
        ("commit_files_status_renamed", *commit_files_status_renamed),
        ("commit_files_status_other", *commit_files_status_other),
        ("commit_files_path", *commit_files_path),
        ("commit_diff_border", *commit_diff_border),
        ("commit_diff_added", *commit_diff_added),
        ("commit_diff_removed", *commit_diff_removed),
        ("commit_diff_hunk", *commit_diff_hunk),
        ("commit_diff_meta", *commit_diff_meta),
        ("commit_diff_context", *commit_diff_context),
        ("commit_scrollbar_thumb", *commit_scrollbar_thumb),
        ("commit_scrollbar_track", *commit_scrollbar_track),
        ("search_overlay_fg", *search_overlay_fg),
        ("search_overlay_bg", *search_overlay_bg),
        ("paren", *paren),
        ("head_marker", *head_marker),
        ("worktree_marker", *worktree_marker),
        ("tag_label", *tag_label),
        ("remote_label", *remote_label),
        ("local_branch_label", *local_branch_label),
        ("stash_label", *stash_label),
    ]);
    map.insert("lane_palette".to_owned(), color_list(lane_palette));
    map.insert("author_palette".to_owned(), color_list(author_palette));
    Value::Object(map)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct PreviewRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::bridge) struct SaveRequest {
    name: String,
    expected_current: String,
    preview_token: String,
}

fn invalid(message: &str) -> BridgeError {
    BridgeError::new("invalid_request", message)
}
fn theme_error(error: impl std::fmt::Display) -> BridgeError {
    BridgeError::new("theme_error", error.to_string())
}
fn stale() -> BridgeError {
    BridgeError::new(
        "stale_target",
        "Theme or configuration changed; reopen the picker.",
    )
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains('\0')
        && Path::new(name).components().count() == 1
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
        && !name.contains(['/', '\\'])
}

fn current(config: &Config, env: &dyn ConfigEnv) -> Result<Config, BridgeError> {
    if !config.loaded_from_env && config.saved_snapshot.is_none() {
        return Ok(config.clone());
    }
    let mut loaded = Config::load_without_theme(env).map_err(theme_error)?;
    loaded.runtime_theme_override = config.runtime_theme_override.clone();
    Ok(loaded)
}

fn resolve(config: &Config, env: &dyn ConfigEnv, name: &str) -> Result<Value, BridgeError> {
    if !valid_name(name) {
        return Err(invalid("Invalid theme name."));
    }
    let theme = load_theme_bounded(name, &config.theme_dirs(env))
        .map_err(|error| BridgeError::new("theme_error", error.to_string()))?;
    Ok(json!({
        "name": name,
        "repo_list": repo_list_section(&theme.repo_list),
        "file_list": file_list_section(&theme.file_list),
        "graph": graph_section(&theme.graph),
    }))
}

fn token(theme: &Value) -> Result<String, BridgeError> {
    let encoded = serde_json::to_vec(theme).map_err(theme_error)?;
    Ok(crate::hash::hex(Sha256::digest(encoded).as_ref()))
}

pub(super) fn query(config: &Config) -> Result<Value, BridgeError> {
    let config = current(config, &RealEnv)?;
    resolve(&config, &RealEnv, config.effective_theme_name())
}

pub(super) fn list(config: &Config) -> Result<Value, BridgeError> {
    list_with_env(config, &RealEnv)
}

fn list_with_env(config: &Config, env: &dyn ConfigEnv) -> Result<Value, BridgeError> {
    let config = current(config, env)?;
    if config.theme_name.len() > 4096 || config.effective_theme_name().len() > 4096 {
        return Err(theme_error(
            "Configured theme name exceeds the supported limit.",
        ));
    }
    let names = discover_all_theme_names_bounded(&config.theme_dirs(env)).map_err(theme_error)?;
    Ok(json!({"current":config.effective_theme_name(),"persisted":config.theme_name,"names":names}))
}

pub(super) fn preview(config: &Config, input: PreviewRequest) -> Result<Value, BridgeError> {
    preview_with_env(config, input, &RealEnv)
}

fn preview_with_env(
    config: &Config,
    input: PreviewRequest,
    env: &dyn ConfigEnv,
) -> Result<Value, BridgeError> {
    let config = current(config, env)?;
    let theme = resolve(&config, env, &input.name)?;
    Ok(json!({"preview_token":token(&theme)?,"theme":theme}))
}

pub(super) fn save(config: &Config, input: SaveRequest) -> Result<Value, BridgeError> {
    save_with_env(config, input, &RealEnv)
}

fn save_with_env(
    config: &Config,
    input: SaveRequest,
    env: &dyn ConfigEnv,
) -> Result<Value, BridgeError> {
    if !valid_name(&input.name)
        || input.expected_current.len() > 4096
        || !crate::hash::is_sha256_hex(&input.preview_token)
    {
        return Err(invalid("Invalid theme selection."));
    }
    if config.runtime_theme_override.is_some() {
        return Err(BridgeError::new(
            "theme_error",
            "A command-line theme override is active; restart Gitpane without --theme before saving a theme.",
        ));
    }
    let mut config = current(config, env)?;
    let theme = resolve(&config, env, &input.name)?;
    if token(&theme)? != input.preview_token {
        return Err(stale());
    }
    config.runtime_theme_override = None;
    config.theme_name = input.name.clone();
    if !config
        .save_theme_if_current(&input.expected_current)
        .map_err(theme_error)?
    {
        return Err(stale());
    }
    let saved = resolve(&config, env, &input.name).map_err(|error| {
        BridgeError::new(
            "outcome_unknown",
            format!(
                "Theme was saved, but could not be reloaded: {}",
                error.message
            ),
        )
    })?;
    if saved != theme {
        return Err(BridgeError::new(
            "outcome_unknown",
            "Theme was saved, but its file changed during the save.",
        ));
    }
    Ok(json!({"theme":saved}))
}
