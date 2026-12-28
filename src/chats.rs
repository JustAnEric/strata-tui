use crate::strata::home_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    pub messages: Vec<(String, String)>,
}

impl ChatSession {
    pub fn new() -> Self {
        let now = now_secs();
        Self {
            id: format!("{now}"),
            title: "New chat".into(),
            updated_at: now,
            messages: Vec::new(),
        }
    }

    pub fn update_title_if_default(&mut self) {
        if self.title != "New chat" {
            return;
        }
        if let Some((_, first)) = self.messages.iter().find(|(r, _)| r == "user") {
            let clean: String = first.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut title: String = clean.chars().take(32).collect();
            if clean.chars().count() > 32 {
                title.push('…');
            }
            if !title.is_empty() {
                self.title = title;
            }
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_secs();
        self.update_title_if_default();
    }
}

fn chats_dir() -> PathBuf {
    home_dir().join(".local/share/strata-tui/chats")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn load_all() -> Vec<ChatSession> {
    let dir = chats_dir();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(sess) = serde_json::from_str::<ChatSession>(&raw) {
                out.push(sess);
            }
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    out
}

pub fn save(session: &ChatSession) {
    if session.messages.is_empty() {
        return;
    }
    let dir = chats_dir();
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(format!("{}.json", session.id));
    if let Ok(raw) = serde_json::to_string_pretty(session) {
        let _ = fs::write(path, raw);
    }
}

pub fn delete(id: &str) {
    let path = chats_dir().join(format!("{id}.json"));
    let _ = fs::remove_file(path);
}
