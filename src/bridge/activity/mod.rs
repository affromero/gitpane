//! State belongs to one initialized editor connection. Never share task data across roots.
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::{
    BridgeError, Scope,
    changes::RepositoryIdentity,
    tasks::{bounded, item_json, parse_filter},
};
use crate::action::Action;
use crate::config::Config;
use crate::session::{
    activity::{build_live_activity, format_ascii_progress, format_vertical_ascii_diagram},
    backends::{LivePane, canonicalize_checked_panes, rex},
    env::Multiplexer,
    liveness,
};
use crate::tasks::{self, TaskFilter, binding::resolve_worktree_task, freshness::RepoTasksState};

#[derive(Default)]
pub(super) struct Dashboard {
    stores: HashMap<PathBuf, (String, RepoTasksState)>,
    stream: Option<Stream>,
}

struct Stream {
    target: String,
    watcher: rex::events::RexEventWatcher,
    rx: UnboundedReceiver<Action>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Poll {
    repo: PathBuf,
    filter: String,
    force: bool,
    links: Vec<Link>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    branch: String,
    task: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wait {
    target: String,
    repo: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    repo: PathBuf,
    backend: String,
    target: Option<String>,
    owners: Vec<Owner>,
    capture: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    path: PathBuf,
    link: Option<Link>,
}

fn config() -> Result<Config, BridgeError> {
    Config::load_read_only().map_err(|err| BridgeError::new("config_error", err.to_string()))
}

fn session_error(message: impl ToString) -> BridgeError {
    BridgeError::new("session_error", message.to_string())
}

fn rex_panes(target: Option<&str>) -> Result<Vec<LivePane>, BridgeError> {
    if target.is_some_and(|s| !rex::parse::valid_id(s)) {
        return Err(session_error("Invalid Rex block ID"));
    }
    let panes = rex::pane_sessions_for(target).map_err(session_error)?;
    if let Some(block) = target
        && !panes.iter().any(|p| p.handle == block)
    {
        return Err(session_error(
            "Rex target is no longer a local terminal block",
        ));
    }
    canonicalize_checked_panes(panes).map_err(session_error)
}

impl Dashboard {
    pub(super) fn poll(&mut self, scope: &Scope, request: Poll) -> Result<Value, BridgeError> {
        let repo = scope.repository(&request.repo)?;
        let identity = RepositoryIdentity::read(&repo)?;
        let fingerprint = identity.fingerprint()?;
        let filter = parse_filter(&request.filter)?;
        let config = config()?;
        let Some(provider) = tasks::resolve_provider(&repo, &config.tasks) else {
            self.stores.remove(&repo);
            return Ok(
                json!({"enabled":config.tasks.enabled, "items":[], "badges":[], "active":0}),
            );
        };
        if self.stores.len() >= 1024 && !self.stores.contains_key(&repo) {
            self.stores.clear();
        }
        let (previous, cache) = self.stores.entry(repo.clone()).or_default();
        if *previous != fingerprint {
            *cache = RepoTasksState::default();
            *previous = fingerprint;
        }
        cache.sync_provider(Some(provider.name()));
        let mut filters = vec![filter];
        if !request.links.is_empty() && filter != TaskFilter::All {
            filters.push(TaskFilter::All);
        }
        let mut errors = Vec::new();
        for f in filters {
            if let Some(generation) =
                cache.begin_request(f, request.force, Instant::now(), provider.stamp(&repo))
            {
                let result = provider.list(&repo, f);
                if scope.repository(&request.repo)? != repo
                    || RepositoryIdentity::read(&repo)? != identity
                {
                    self.stores.remove(&repo);
                    return Err(BridgeError::new(
                        "stale_target",
                        "Repository changed during task refresh",
                    ));
                }
                cache.complete_request(generation, result, Instant::now());
            }
            if let Some(error) = cache.snapshots.get(&f).and_then(|s| s.error.as_ref()) {
                errors.push(error.clone());
            }
        }
        let tasks = cache.all_known_tasks();
        let badges: Vec<_> = request
            .links
            .iter()
            .map(|link| {
                resolve_worktree_task(&link.branch, link.task.as_deref(), &tasks)
                    .map(|badge| json!({"id":badge.id, "readiness":badge.readiness.label()}))
            })
            .collect();
        let items: Vec<_> = cache
            .snapshots
            .get(&filter)
            .and_then(|s| s.data.as_ref())
            .into_iter()
            .flat_map(|list| list.items.iter().cloned())
            .map(item_json)
            .collect();
        bounded(
            json!({"enabled":true, "provider":provider.name(), "filter":filter.label(),
            "items":items,"active":cache.active_count(),"badges":badges,"error":errors.join("\n")}),
        )
    }

    // A separate client waits for invalidation only. No raw Rex events, paths or output
    // leave this process. Re-probe scopes after every event, including focus changes.
    pub(super) fn wait(&mut self, scope: &Scope, request: Wait) -> Result<Value, BridgeError> {
        scope.repository(&request.repo)?;
        if self
            .stream
            .as_ref()
            .is_none_or(|s| s.target != request.target)
        {
            self.stream = None;
            let config = config()?;
            if !config.ui.show_liveness || !config.tasks.enabled {
                return Err(session_error("Activity disabled"));
            }
            rex_panes(Some(&request.target))?;
            let (tx, rx) = unbounded_channel();
            let watcher = rex::events::RexEventWatcher::for_editor(tx, &request.target)
                .ok_or_else(|| session_error("Cannot watch Rex block"))?;
            self.stream = Some(Stream {
                target: request.target,
                watcher,
                rx,
            });
        }
        let stream = self.stream.as_mut().expect("stream initialized");
        let start = Instant::now();
        loop {
            match stream.rx.try_recv() {
                Ok(_) => {
                    for _ in 0..256 {
                        if stream.rx.try_recv().is_err() {
                            break;
                        }
                    }
                    return Ok(json!({"changed":true}));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    self.stream = None;
                    return Err(session_error("Rex event stream stopped"));
                }
                Err(_) if start.elapsed() >= Duration::from_secs(1) => {
                    return Ok(json!({"changed":false, "connected":stream.watcher.connected()}));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(15)),
            }
        }
    }

    pub(super) fn snapshot(&self, scope: &Scope, request: Snapshot) -> Result<Value, BridgeError> {
        let config = config()?;
        if !config.ui.show_liveness || !config.tasks.enabled {
            return Ok(json!({"items":[], "backend":null}));
        }
        let mux = match request.backend.as_str() {
            "auto" => Multiplexer::detect().map_err(session_error)?,
            kind => Multiplexer::from_name(kind).ok_or_else(|| session_error("Unknown backend"))?,
        };
        if mux == Multiplexer::None {
            return Ok(json!({"items":[], "backend":null}));
        }
        let repo = scope.repository(&request.repo)?;
        let identity = RepositoryIdentity::read(&repo)?;
        let fingerprint = identity.fingerprint()?;
        let tasks = self
            .stores
            .get(&repo)
            .filter(|(id, _)| *id == fingerprint)
            .map(|(_, cache)| cache.all_known_tasks())
            .unwrap_or_default();
        if request.owners.len() > 1024 {
            return Err(session_error("Too many activity owners"));
        }
        let owners = request
            .owners
            .iter()
            .map(|owner| {
                let path = scope.repository(&owner.path)?;
                let id = RepositoryIdentity::read(&path)?;
                Ok((path, id))
            })
            .collect::<Result<Vec<_>, BridgeError>>()?;
        let probe = || {
            if mux == Multiplexer::Rex {
                rex_panes(request.target.as_deref())
            } else {
                liveness::checked_pane_sessions(mux.name()).map_err(session_error)
            }
        };
        let panes = probe()?;
        let owner_for = |pane: &LivePane| {
            owners
                .iter()
                .enumerate()
                .filter(|(_, (path, _))| pane.cwd.starts_with(path))
                .max_by_key(|(_, (path, _))| path.as_os_str().len())
                .map(|(i, _)| i)
        };
        let focus = panes.iter().find(|p| p.focused).and_then(owner_for);
        let mut matched: Vec<_> = panes
            .iter()
            .filter_map(|pane| {
                let index = owner_for(pane)?;
                if !owners[index].1.same_common(&identity)
                    || pane
                        .status
                        .as_ref()
                        .and_then(|s| s.app.as_deref())
                        .is_some_and(|app| app.eq_ignore_ascii_case("gitpane"))
                {
                    return None;
                }
                Some((pane, index))
            })
            .collect();
        matched.sort_by_key(|(p, _)| {
            (
                std::cmp::Reverse(p.focused),
                std::cmp::Reverse(p.status.as_ref().map(|s| s.state.priority())),
                &p.handle,
            )
        });
        let mut items = Vec::new();
        let mut captured = false;
        for (i, (pane, index)) in matched.iter().take(32).enumerate() {
            let link = request.owners[*index].link.as_ref();
            let badge =
                link.and_then(|l| resolve_worktree_task(&l.branch, l.task.as_deref(), &tasks));
            let bound = badge.and_then(|b| {
                tasks
                    .iter()
                    .find(|task| task.id.eq_ignore_ascii_case(&b.id))
            });
            let tail = if request.capture && i < 4 {
                mux.capture_pane_activity(&pane.handle)
            } else {
                None
            };
            captured |= tail.is_some();
            let card = build_live_activity(
                pane,
                tail.as_ref(),
                link.map(|l| l.branch.as_str()),
                bound,
                &tasks,
            );
            items.push(json!({"owner":index,"handle":card.handle,"focused":pane.focused,
                "location":card.location,"app":card.app,"tag":card.state_tag,"state":card.state.map(|s|s.as_str()),
                "goal":card.goal,"now":card.now_lines,"progress":format_ascii_progress(&card.steps, 72),
                "diagram":format_vertical_ascii_diagram(&card.steps),"tail":card.recent_tail}));
        }
        if captured {
            let fresh = probe()?;
            items.retain(|item| {
                fresh.iter().any(|p| {
                    item["handle"] == p.handle && owner_for(p).is_some_and(|i| item["owner"] == i)
                })
            });
        }
        for (input, (path, id)) in request.owners.iter().zip(owners) {
            if scope.repository(&input.path)? != path || RepositoryIdentity::read(&path)? != id {
                return Err(BridgeError::new("stale_target", "Activity owner changed"));
            }
        }
        bounded(
            json!({"backend":mux.name(),"items":items,"focus":focus,"omitted":matched.len().saturating_sub(32)}),
        )
    }
}
