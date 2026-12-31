//! Backend events → frontend. There are only three.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::types::{OpId, RepoId, RepoOpState};

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKindEv {
    Refs,
    Index,
    Worktree,
    Head,
    Stash,
}

impl ChangeKindEv {
    pub const ALL: [ChangeKindEv; 5] = [
        ChangeKindEv::Refs,
        ChangeKindEv::Index,
        ChangeKindEv::Worktree,
        ChangeKindEv::Head,
        ChangeKindEv::Stash,
    ];
}

/// Beyond this many worktree paths, `RepoChanged.paths` is `None` (the front rereads as if unknown).
pub const MAX_CHANGED_PATHS: usize = 256;

/// Payload of `repo:changed`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoChanged {
    pub repo_id: RepoId,
    pub kinds: Vec<ChangeKindEv>,
    /// With `worktree` only: the worktree paths concerned (files or folders, relative to the workdir, `/`
    /// separators, sorted), at most [`MAX_CHANGED_PATHS`]. `None`: unknown, any path may have changed.
    #[serde(default)]
    pub paths: Option<Vec<String>>,
}

/// Payload of `op:progress`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpProgress {
    pub op_id: OpId,
    pub label: String,
    pub percent: Option<f32>,
}

/// Payload of `op:state`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpStateEvent {
    pub repo_id: RepoId,
    pub state: Option<RepoOpState>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    RepoChanged(RepoChanged),
    OpProgress(OpProgress),
    OpState(OpStateEvent),
}

impl Event {
    /// Name Tauri of the event.
    pub fn name(&self) -> &'static str {
        match self {
            Event::RepoChanged(_) => "repo:changed",
            Event::OpProgress(_) => "op:progress",
            Event::OpState(_) => "op:state",
        }
    }

    /// The JSON payload sent with the event. The payloads are plain structs, so serializing cannot fail in practice;
    /// if it ever does, the failure is logged and the front receives `null`.
    pub fn payload(&self) -> serde_json::Value {
        match self {
            Event::RepoChanged(p) => serde_json::to_value(p),
            Event::OpProgress(p) => serde_json::to_value(p),
            Event::OpState(p) => serde_json::to_value(p),
        }
        .unwrap_or_else(|err| {
            tracing::error!(event = self.name(), %err, "event payload failed to serialize");
            serde_json::Value::Null
        })
    }
}

/// Destination of events (Tauri in production, collector in test).
pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: Event);
}

/// Sink who doesn't know anything.
pub struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _event: Event) {}
}

/// Sink that memorizes events (integration tests).
#[derive(Default)]
pub struct CollectSink {
    events: Mutex<Vec<Event>>,
}

impl CollectSink {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// The collected events. A panic in another thread cannot leave the list half-written, so a poisoned lock is
    /// still read.
    fn lock(&self) -> MutexGuard<'_, Vec<Event>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn events(&self) -> Vec<Event> {
        self.lock().clone()
    }
    pub fn clear(&self) {
        self.lock().clear();
    }
    pub fn count(&self, name: &str) -> usize {
        self.lock().iter().filter(|e| e.name() == name).count()
    }
    pub fn repo_changed(&self) -> Vec<RepoChanged> {
        self.lock()
            .iter()
            .filter_map(|e| {
                if let Event::RepoChanged(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn op_states(&self) -> Vec<OpStateEvent> {
        self.lock()
            .iter()
            .filter_map(|e| {
                if let Event::OpState(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    pub fn op_progress(&self) -> Vec<OpProgress> {
        self.lock()
            .iter()
            .filter_map(|e| {
                if let Event::OpProgress(c) = e {
                    Some(c.clone())
                } else {
                    None
                }
            })
            .collect()
    }
}

impl EventSink for CollectSink {
    fn emit(&self, event: Event) {
        self.lock().push(event);
    }
}
