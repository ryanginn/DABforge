//! Who edits the config now and who saved it last. Every page of the web UI that edits the config
//! tells this every few seconds what it has changed and not saved yet, and hears in return who
//! else is editing and whether the saved config changed meanwhile: two people in two browsers know
//! of each other before one saves over the other.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;

/// A page that has not told anything for this long is closed.
const GONE: Duration = Duration::from_secs(20);
/// What a page tells of its changes: the first ones, in words.
const MAX_CHANGES: usize = 8;

struct Tab {
    who: String,
    since: Instant,
    seen: Instant,
    changes: Vec<String>,
}

/// Another page with changes not saved yet.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Editor {
    /// the login (empty without logins)
    pub who: String,
    /// seconds since its first change not saved
    pub for_s: u64,
    pub changes: Vec<String>,
}

/// The last save made through the web UI or the API.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    /// seconds since 1970
    pub at: u64,
    pub who: String,
    /// the page it came from (empty: the API)
    pub tab: String,
}

#[derive(Default)]
pub struct Editing {
    tabs: Mutex<HashMap<String, Tab>>,
    saved: Mutex<Option<Saved>>,
}

impl Editing {
    /// A page tells what it has changed and not saved (nothing: it has no changes, or it closes).
    pub fn report(&self, tab: &str, who: &str, changes: Vec<String>) {
        self.report_at(tab, who, changes, Instant::now())
    }

    fn report_at(&self, tab: &str, who: &str, mut changes: Vec<String>, now: Instant) {
        let mut tabs = self.tabs.lock();
        tabs.retain(|_, t| now.duration_since(t.seen) < GONE);
        if changes.is_empty() {
            tabs.remove(tab);
            return;
        }
        changes.truncate(MAX_CHANGES);
        let t = tabs.entry(tab.to_string()).or_insert(Tab { who: who.to_string(), since: now, seen: now, changes: Vec::new() });
        t.who = who.to_string();
        t.seen = now;
        t.changes = changes;
    }

    /// The pages other than `tab` that have changes not saved, the longest edited first.
    pub fn others(&self, tab: &str) -> Vec<Editor> {
        self.others_at(tab, Instant::now())
    }

    fn others_at(&self, tab: &str, now: Instant) -> Vec<Editor> {
        let tabs = self.tabs.lock();
        let mut out: Vec<(Instant, Editor)> = tabs
            .iter()
            .filter(|(k, t)| k.as_str() != tab && now.duration_since(t.seen) < GONE)
            .map(|(_, t)| (t.since, Editor { who: t.who.clone(), for_s: now.duration_since(t.since).as_secs(), changes: t.changes.clone() }))
            .collect();
        out.sort_by_key(|(since, _)| *since);
        out.into_iter().map(|(_, e)| e).collect()
    }

    /// A save went through: the page that made it has nothing unsaved any more.
    pub fn saved(&self, who: &str, tab: &str) {
        self.tabs.lock().remove(tab);
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        *self.saved.lock() = Some(Saved { at, who: who.to_string(), tab: tab.to_string() });
    }

    pub fn last_save(&self) -> Option<Saved> {
        self.saved.lock().clone()
    }
}

/// The version of the saved config: when its file last changed (in ms), whoever changed it.
pub fn revision(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_know_of_each_other_until_they_save_or_go() {
        let e = Editing::default();
        let t0 = Instant::now();
        e.report_at("a", "ann", vec!["mux One: label".into()], t0);
        e.report_at("b", "bob", vec!["station Two: slides".into(); 12], t0 + Duration::from_secs(5));
        // each sees the other, not itself
        let seen_by_b = e.others_at("b", t0 + Duration::from_secs(6));
        assert_eq!((seen_by_b.len(), seen_by_b[0].who.as_str(), seen_by_b[0].for_s), (1, "ann", 6));
        let seen_by_a = e.others_at("a", t0 + Duration::from_secs(6));
        assert_eq!((seen_by_a[0].who.as_str(), seen_by_a[0].changes.len()), ("bob", MAX_CHANGES));
        // a page that changes more keeps the time of its first change
        e.report_at("a", "ann", vec!["mux One: label".into(), "mux One: channel".into()], t0 + Duration::from_secs(9));
        assert_eq!(e.others_at("b", t0 + Duration::from_secs(10))[0].for_s, 10);
        // a save ends what the page had; one with nothing left says so; a silent one is gone
        e.saved("ann", "a");
        assert!(e.others_at("b", t0 + Duration::from_secs(10)).is_empty());
        assert_eq!(e.last_save().map(|s| (s.who, s.tab)), Some(("ann".into(), "a".into())));
        e.report_at("a", "ann", vec!["x".into()], t0 + Duration::from_secs(11));
        e.report_at("a", "ann", vec![], t0 + Duration::from_secs(12));
        assert!(e.others_at("b", t0 + Duration::from_secs(12)).is_empty());
        e.report_at("c", "cid", vec!["x".into()], t0 + Duration::from_secs(12));
        assert!(e.others_at("b", t0 + Duration::from_secs(12) + GONE).is_empty(), "a page that stopped telling is gone");
    }
}
