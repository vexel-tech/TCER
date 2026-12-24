//! Pi (`~/.pi`, upstream `earendil-works/pi`) local-session reader.
//!
//! Ported 1:1 from `tcer/core/pi_reader.py`: thin wrapper reusing `omp` parsing
//! verbatim while discovering sessions under `~/.pi/agent/sessions` and tagging
//! `source = "pi"` / `entrypoint = "pi"`.

use crate::loc::SessionLoc;
use crate::models::{ProjectRef, SessionMeta, TokenUsage};
use crate::paths::pi_sessions_dir;
use crate::readers::omp;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const NO_CWD_KEY: &str = "__pi_no_cwd__";
pub const NO_CWD_LABEL: &str = "Pi 无工作目录";

pub use omp::{
    aggregate_usage, classify_omp_tool, has_loc_signal, iter_events, loc_scan, read_conversation,
    read_user_messages, read_user_messages_timed, scan_folded, session_loc_full, subagent_files,
};

pub fn discover_sessions() -> Vec<PathBuf> {
    omp::discover_sessions_in(&pi_sessions_dir(), false)
}

pub fn list_project_refs() -> Vec<ProjectRef> {
    omp::list_project_refs_for("pi", discover_sessions(), NO_CWD_KEY, NO_CWD_LABEL)
}

pub fn resolve_project(project: &str) -> Option<ProjectRef> {
    omp::resolve_project_in(list_project_refs(), project)
}

pub fn sessions_for_ref(r: &ProjectRef) -> Vec<PathBuf> {
    omp::sessions_for_ref(r)
}

pub fn sessions_for_project(project: &str) -> Vec<PathBuf> {
    resolve_project(project)
        .map(|r| sessions_for_ref(&r))
        .unwrap_or_default()
}

pub fn read_session_meta(path: &Path) -> SessionMeta {
    let mut meta = omp::read_session_meta(path);
    meta.entrypoint = Some("pi".to_string());
    meta.source = "pi".to_string();
    meta
}

pub fn scan_file(path: &Path, is_subagent: bool) -> (SessionMeta, TokenUsage, (SessionLoc, bool)) {
    let (mut meta, u, loc_res) = omp::scan_file(path, is_subagent);
    meta.entrypoint = Some("pi".to_string());
    meta.source = "pi".to_string();
    (meta, u, loc_res)
}

pub fn collect_events(path: &Path) -> Vec<Value> {
    omp::collect_events(path)
}
