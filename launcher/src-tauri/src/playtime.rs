//! ZvkVI: time played, for the home page.
//!
//! Each game session's length is added to `playtime.json` beside the
//! launcher's configuration when the game exits: the total, the number of
//! sessions, the last session's start and end and its length. A session
//! shorter than ten seconds (a start that failed) is not counted.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const FILE: &str = "playtime.json";
/// Shorter sessions are failed starts.
const MIN_SESSION: u64 = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Playtime {
    /// Seconds played over every session.
    pub total_seconds: u64,
    /// Sessions counted.
    pub sessions: u64,
    /// Unix seconds when the last session ended (0: never played).
    pub last_played: u64,
    /// That session's length in seconds.
    pub last_session_seconds: u64,
    /// The longest session in seconds.
    pub longest_session_seconds: u64,
}

impl Playtime {
    fn add(&mut self, started: u64, ended: u64) -> bool {
        let length = ended.saturating_sub(started);
        if length < MIN_SESSION {
            return false;
        }
        self.total_seconds = self.total_seconds.saturating_add(length);
        self.sessions = self.sessions.saturating_add(1);
        self.last_played = ended;
        self.last_session_seconds = length;
        self.longest_session_seconds = self.longest_session_seconds.max(length);
        true
    }
}

/// What `base` holds (nothing played when the file is missing or unreadable).
pub fn read(base: &Path) -> Playtime {
    std::fs::read(base.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Adds a session that started at `started` (Unix seconds) and ends now.
pub fn record(base: &Path, started: u64) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut played = read(base);
    if played.add(started, now)
        && let Ok(bytes) = serde_json::to_vec_pretty(&played)
    {
        let _ = crate::settings::atomic_write(&base.join(FILE), &bytes);
    }
}

#[tauri::command]
pub fn playtime_stats(state: tauri::State<'_, crate::Launcher>) -> Playtime {
    read(&state.base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_add_up_and_short_ones_do_not_count() {
        let mut p = Playtime::default();
        assert!(!p.add(100, 105));
        assert_eq!(p, Playtime::default());
        assert!(p.add(1_000, 4_600));
        assert!(p.add(10_000, 10_600));
        assert_eq!(p.total_seconds, 4_200);
        assert_eq!(p.sessions, 2);
        assert_eq!(p.last_played, 10_600);
        assert_eq!(p.last_session_seconds, 600);
        assert_eq!(p.longest_session_seconds, 3_600);
    }

    #[test]
    fn recorded_sessions_survive_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), Playtime::default());
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() - 120;
        record(dir.path(), started);
        let p = read(dir.path());
        assert_eq!(p.sessions, 1);
        assert!(p.total_seconds >= 120);
    }
}
