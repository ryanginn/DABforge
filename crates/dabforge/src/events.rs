//! Event log: what DABforge did and what happened (switches, announcements, failovers, saves), in
//! memory for the web UI and on stderr.

use std::collections::VecDeque;
use std::sync::OnceLock;

use parking_lot::Mutex;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    /// unix seconds
    pub at: u64,
    pub kind: &'static str,
    pub text: String,
}

fn ring() -> &'static Mutex<VecDeque<Event>> {
    static R: OnceLock<Mutex<VecDeque<Event>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(VecDeque::with_capacity(1000)))
}

pub fn log(kind: &'static str, text: impl Into<String>) {
    let text = text.into();
    eprintln!("{kind}: {text}");
    let mut r = ring().lock();
    if r.len() >= 1000 {
        r.pop_front();
    }
    r.push_back(Event { at: dabforge_monitor::unix_now(), kind, text });
}

/// Newest first.
pub fn recent(n: usize) -> Vec<Event> {
    ring().lock().iter().rev().take(n).cloned().collect()
}
