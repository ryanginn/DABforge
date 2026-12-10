//! New versions: the releases publish a manifest (the version, the files, their checksums) signed
//! with the release key. DABforge looks at it twice a day and says when a newer version is out; it
//! is installed when the operator asks (a restart interrupts every mux for a few seconds) and only
//! where the program can replace its own file (not in a container: there the image is updated).
//!
//! A program built from the sources of a fork (install-source.sh) has no releases to look at:
//! the installer notes beside it which repository, branch and commit it was built from, and the
//! look is at the commits of that branch since; updating is running the installer again.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::server::App;

/// Where the releases are.
pub const REPO: &str = "techkrzysiek/dabforge";

/// The key the manifests are signed with (Ed25519; the same one install.sh checks).
const KEY: [u8; 32] =
    [0x6d, 0xcd, 0x94, 0x07, 0x35, 0x22, 0x26, 0xdf, 0x10, 0x47, 0x2b, 0x0c, 0x8f, 0x49, 0xf5, 0x22, 0x05, 0xc5, 0xcd, 0x0b, 0x4c, 0x91, 0xf4, 0x4c, 0x55, 0xaa, 0x18, 0x26, 0x09, 0x3a, 0x85, 0xe1];

#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateState {
    pub current: String,
    /// the newest version released, when the look went well
    pub latest: Option<String>,
    /// a newer version than this one is out
    pub newer: bool,
    /// seconds since 1970 of the last look
    pub checked: Option<u64>,
    pub error: Option<String>,
    /// this program can replace its own file
    pub can_install: bool,
    /// why not, in words
    pub how: String,
    /// looking for new versions is switched on
    pub checking: bool,
    /// built from source: where from, and what came on that branch since
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceBuild>,
}

/// What install-source.sh built this program from.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SourceBuild {
    /// the repository as it was cloned, e.g. https://github.com/owner/repo
    pub repo: String,
    pub branch: String,
    /// the commit built (full or short), empty when unknown
    pub commit: String,
    /// the day it was built
    pub built: String,
    /// commits on the branch since the one built, when the look went well
    pub behind: Option<u32>,
    /// their first lines, newest first (at most 20)
    pub changes: Vec<String>,
    /// the commit the branch is at now (short)
    pub head: Option<String>,
    /// the command that builds and installs the branch as it is now
    pub command: String,
}

/// The note install-source.sh leaves beside the program: `key=value` lines (repo, branch,
/// commit, built), or the one line of the first installers ("built from URL (sha) on day").
pub fn parse_marker(text: &str) -> SourceBuild {
    let mut b = SourceBuild { branch: "main".into(), ..Default::default() };
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim().to_string();
            match k.trim() {
                "repo" => b.repo = v,
                "branch" if !v.is_empty() => b.branch = v,
                "commit" => b.commit = v,
                "built" => b.built = v,
                _ => {}
            }
        } else if let Some(rest) = line.trim().strip_prefix("built from ") {
            let (repo, rest) = rest.split_once(" (").unwrap_or((rest, ""));
            let (commit, day) = rest.split_once(") on ").unwrap_or((rest.trim_end_matches(')'), ""));
            b.repo = repo.trim().to_string();
            b.commit = if commit == "local" { String::new() } else { commit.to_string() };
            b.built = day.trim().to_string();
        }
    }
    b.command = update_command(&b.repo, &b.branch);
    b
}

/// "owner/repo" of a repository on GitHub, by its address.
pub fn github_name(repo: &str) -> Option<String> {
    let r = repo.trim().trim_end_matches('/').trim_end_matches(".git");
    let path = r.strip_prefix("https://github.com/").or_else(|| r.strip_prefix("http://github.com/")).or_else(|| r.strip_prefix("git@github.com:"))?;
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && parts.next().is_none()).then(|| format!("{owner}/{name}"))
}

fn update_command(repo: &str, branch: &str) -> String {
    let script = match github_name(repo) {
        Some(n) => format!("https://raw.githubusercontent.com/{n}/{branch}/install-source.sh"),
        None => "<the install-source.sh of the checkout>".into(),
    };
    format!("curl -fsSL {script} | sudo sh -s -- --repo {repo} --branch {branch}")
}

fn source_build() -> Option<SourceBuild> {
    let exe = std::env::current_exe().ok()?;
    let text = std::fs::read_to_string(exe.parent()?.join("BUILT-FROM-SOURCE")).ok()?;
    Some(parse_marker(&text))
}

/// The commits on the branch since the one built: (how many, their first lines newest first,
/// the commit the branch is at).
fn commits_since(b: &SourceBuild) -> Result<(u32, Vec<String>, String), String> {
    let name = github_name(&b.repo).ok_or_else(|| format!("{} is not on GitHub: pull the checkout and run install-source.sh again", b.repo))?;
    let api = |path: &str| -> Result<serde_json::Value, String> {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build();
        let r = agent.get(&format!("https://api.github.com/repos/{name}/{path}")).set("User-Agent", "dabforge").set("Accept", "application/vnd.github+json").call();
        match r {
            Ok(r) => r.into_json().map_err(|e| e.to_string()),
            Err(ureq::Error::Status(404, _)) => Err(format!("GitHub does not know {name} at {path} (a private repository, or a branch rewritten since the build?)")),
            Err(ureq::Error::Status(403 | 429, _)) => Err("GitHub asks to wait (too many looks from this address): try again in an hour".into()),
            Err(e) => Err(e.to_string()),
        }
    };
    let first_line = |c: &serde_json::Value| c["commit"]["message"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string();
    let short = |sha: &str| sha.chars().take(7).collect::<String>();
    if b.commit.is_empty() {
        // a build of a checkout whose commit is unknown: only where the branch is now
        let head = api(&format!("commits/{}", b.branch))?;
        return Ok((0, vec![first_line(&head)], short(head["sha"].as_str().unwrap_or(""))));
    }
    Ok(read_compare(&api(&format!("compare/{}...{}", b.commit, b.branch))?, &b.commit))
}

/// The answer of GitHub's compare (built commit...branch): how many commits came since, their
/// first lines newest first (not the merges of pull requests: the commits they bring say more),
/// and the commit the branch is at (short).
fn read_compare(cmp: &serde_json::Value, built: &str) -> (u32, Vec<String>, String) {
    let short = |sha: &str| sha.chars().take(7).collect::<String>();
    let behind = cmp["ahead_by"].as_u64().unwrap_or(0) as u32;
    let commits = cmp["commits"].as_array().cloned().unwrap_or_default();
    let head = commits.last().and_then(|c| c["sha"].as_str()).map(short).unwrap_or_else(|| short(built));
    let changes = commits
        .iter()
        .rev()
        .filter(|c| c["parents"].as_array().map_or(0, Vec::len) < 2)
        .take(20)
        .map(|c| c["commit"]["message"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string())
        .collect();
    (behind, changes, head)
}

pub type Shared = Arc<Mutex<UpdateState>>;

fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    }
}

/// "0.10.2" is newer than "0.9.12": by numbers, part by part.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.trim_start_matches('v').split(['.', '-']).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) > parts(b)
}

/// Whether `sig` is the release key's signature of `text`.
pub fn signed(text: &[u8], sig: &[u8], key: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(text, sig).is_ok()
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).build();
    let r = agent.get(url).set("User-Agent", "dabforge").call().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    r.into_reader().take(limit).read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The manifest of the latest release, its signature checked.
fn manifest() -> Result<serde_json::Value, String> {
    let base = format!("https://github.com/{REPO}/releases/latest/download");
    let text = get(&format!("{base}/latest.json"), 1 << 20)?;
    let sig = get(&format!("{base}/latest.json.sig"), 4096)?;
    if !signed(&text, &sig, &KEY) {
        return Err("the manifest of the release is not signed with the release key".into());
    }
    serde_json::from_slice(&text).map_err(|e| e.to_string())
}

/// Where this program is and whether it can be replaced there.
fn own_file() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if std::path::Path::new("/.dockerenv").exists() {
        return Err("in a container: pull the new image and start the container again".into());
    }
    let dir = exe.parent().ok_or("no folder")?;
    // built from the sources of a fork (install-source.sh): a release would replace it with
    // another program
    if dir.join("BUILT-FROM-SOURCE").exists() {
        return Err("built from source: run install-source.sh again to update".into());
    }
    let probe = dir.join(".dabforge-update-probe");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(exe)
        }
        Err(_) => Err(format!("the program may not write to {}: run install.sh again to update", dir.display())),
    }
}

fn look(state: &Shared) {
    let source = state.lock().source.clone();
    if let Some(b) = source {
        let r = commits_since(&b);
        let mut s = state.lock();
        s.checked = Some(dabforge_monitor::unix_now());
        let Some(src) = s.source.as_mut() else { return };
        match r {
            Ok((behind, changes, head)) => {
                src.behind = Some(behind);
                src.changes = changes;
                src.head = Some(head.clone());
                s.newer = behind > 0;
                s.latest = Some(head);
                s.error = None;
            }
            Err(e) => s.error = Some(e),
        }
        return;
    }
    let r = manifest();
    let mut s = state.lock();
    s.checked = Some(dabforge_monitor::unix_now());
    match r {
        Ok(m) => {
            let latest = m["version"].as_str().unwrap_or("").to_string();
            s.newer = !latest.is_empty() && newer(&latest, &s.current);
            s.latest = Some(latest).filter(|v| !v.is_empty());
            s.error = None;
        }
        Err(e) => s.error = Some(e),
    }
}

/// Starts looking for new versions: soon after the start, then twice a day.
pub fn spawn(checking: bool, stop: Arc<std::sync::atomic::AtomicBool>) -> Shared {
    let (can_install, how) = match own_file() {
        Ok(_) => (true, String::new()),
        Err(why) => (false, why),
    };
    let state: Shared = Arc::new(Mutex::new(UpdateState { current: env!("CARGO_PKG_VERSION").into(), can_install, how, checking, source: source_build(), ..Default::default() }));
    if checking {
        let st = state.clone();
        let _ = std::thread::Builder::new().name("update".into()).spawn(move || {
            let mut wait = 90u64;
            loop {
                for _ in 0..wait {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                look(&st);
                wait = 12 * 3600;
            }
        });
    }
    state
}

pub async fn status(State(app): State<Arc<App>>) -> Json<UpdateState> {
    Json(app.update.lock().clone())
}

/// Looks now, whatever the setting.
pub async fn check(State(app): State<Arc<App>>) -> Json<UpdateState> {
    let st = app.update.clone();
    let _ = tokio::task::spawn_blocking(move || look(&st)).await;
    Json(app.update.lock().clone())
}

/// Downloads the latest release for this machine, checks it and puts it in the place of this
/// program. The file that ran stays next to it as `.old`.
fn install() -> Result<String, String> {
    let exe = own_file()?;
    let m = manifest()?;
    let version = m["version"].as_str().ok_or("the manifest names no version")?.to_string();
    let program = fetch_program(&m["files"][format!("dabforge-linux-{}", arch())])?;
    // ODR-DabMux, the multiplexer of the muxes, beside the program when the release has it
    let odr = match m["files"][format!("odr-dabmux-linux-{}", arch())]["url"].as_str() {
        Some(_) => Some(fetch_program(&m["files"][format!("odr-dabmux-linux-{}", arch())])?),
        None => None,
    };
    put_program(&exe, &program)?;
    if let (Some(odr), Some(dir)) = (odr, exe.parent()) {
        put_program(&dir.join("odr-dabmux"), &odr)?;
    }
    Ok(version)
}

/// A program of the manifest: downloaded, its checksum checked, unpacked.
fn fetch_program(entry: &serde_json::Value) -> Result<Vec<u8>, String> {
    let (url, sha) = (entry["url"].as_str().ok_or("the release has no build for this machine")?, entry["sha256"].as_str().unwrap_or(""));
    if !url.starts_with(&format!("https://github.com/{REPO}/")) {
        return Err("the manifest points somewhere else than the releases".into());
    }
    let packed = get(url, 512 << 20)?;
    let sum: String = Sha256::digest(&packed).iter().map(|b| format!("{b:02x}")).collect();
    if !sum.eq_ignore_ascii_case(sha) {
        return Err("the checksum of the download does not match the manifest".into());
    }
    let mut program = Vec::new();
    flate2::read::GzDecoder::new(&packed[..]).read_to_end(&mut program).map_err(|e| format!("unpacking: {e}"))?;
    if !program.starts_with(b"\x7fELF") {
        return Err("the download is not a program".into());
    }
    Ok(program)
}

/// Puts `program` in the place of `path`; the file that was there stays next to it as `.old`.
fn put_program(path: &std::path::Path, program: &[u8]) -> Result<(), String> {
    let new = path.with_extension("new");
    std::fs::write(&new, program).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::rename(path, path.with_extension("old"));
    std::fs::rename(&new, path).map_err(|e| e.to_string())
}

/// Installs the latest version and starts it in place of this one (the muxes stop for the few
/// seconds that takes).
pub async fn install_now(State(app): State<Arc<App>>) -> (StatusCode, String) {
    match tokio::task::spawn_blocking(install).await.unwrap_or_else(|e| Err(e.to_string())) {
        Ok(version) => {
            crate::events::log("update", format!("version {version} installed, starting it"));
            crate::server::restart_soon(&app);
            (StatusCode::ACCEPTED, format!("version {version} installed, starting it"))
        }
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_of_a_build_from_source() {
        let b = parse_marker("repo=https://github.com/ryanginn/DABforge\nbranch=main\ncommit=477a973abc\nbuilt=2026-12-10\n");
        assert_eq!((b.repo.as_str(), b.branch.as_str(), b.commit.as_str(), b.built.as_str()), ("https://github.com/ryanginn/DABforge", "main", "477a973abc", "2026-12-10"));
        assert_eq!(b.command, "curl -fsSL https://raw.githubusercontent.com/ryanginn/DABforge/main/install-source.sh | sudo sh -s -- --repo https://github.com/ryanginn/DABforge --branch main");
        // the one line of the first installers
        let old = parse_marker("built from https://github.com/ryanginn/DABforge (f7eae86) on 2026-12-09\n");
        assert_eq!((old.repo.as_str(), old.branch.as_str(), old.commit.as_str(), old.built.as_str()), ("https://github.com/ryanginn/DABforge", "main", "f7eae86", "2026-12-09"));
        assert_eq!(parse_marker("built from /src (local) on 2026-12-09").commit, "");
        assert_eq!(github_name("https://github.com/a/b.git").as_deref(), Some("a/b"));
        assert_eq!(github_name("git@github.com:a/b").as_deref(), Some("a/b"));
        assert_eq!(github_name("https://gitlab.com/a/b"), None);
    }

    #[test]
    fn what_came_on_the_branch() {
        let cmp = serde_json::json!({
            "ahead_by": 3,
            "commits": [
                { "sha": "aaaaaaa111", "parents": [{}], "commit": { "message": "First\n\nbody" } },
                { "sha": "bbbbbbb222", "parents": [{}], "commit": { "message": "Second" } },
                { "sha": "ccccccc333", "parents": [{}, {}], "commit": { "message": "Merge pull request #3" } }
            ]
        });
        assert_eq!(read_compare(&cmp, "f7eae86"), (3, vec!["Second".to_string(), "First".to_string()], "ccccccc".to_string()));
        assert_eq!(read_compare(&serde_json::json!({ "ahead_by": 0, "commits": [] }), "f7eae86123"), (0, vec![], "f7eae86".to_string()));
    }

    #[test]
    fn versions_compare_by_numbers() {
        assert!(newer("0.10.2", "0.9.12"));
        assert!(newer("v1.0.0", "0.99.9"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.2.9", "0.3.0"));
    }

    #[test]
    fn only_the_release_key_signs() {
        // a key pair made for this test, and a signature of the text below made with it
        let key = [
            0x3d, 0x40, 0x17, 0xc3, 0xe8, 0x43, 0x89, 0x5a, 0x92, 0xb7, 0x0a, 0xa7, 0x4d, 0x1b, 0x7e, 0xbc, 0x9c, 0x98, 0x2c, 0xcf, 0x2e, 0xc4, 0x96, 0x8c, 0xc0, 0xcd, 0x55, 0xf1, 0x2a, 0xf4, 0x66,
            0x0c,
        ];
        let sig = [
            0x92, 0xa0, 0x09, 0xa9, 0xf0, 0xd4, 0xca, 0xb8, 0x72, 0x0e, 0x82, 0x0b, 0x5f, 0x64, 0x25, 0x40, 0xa2, 0xb2, 0x7b, 0x54, 0x16, 0x50, 0x3f, 0x8f, 0xb3, 0x76, 0x22, 0x23, 0xeb, 0xdb, 0x69,
            0xda, 0x08, 0x5a, 0xc1, 0xe4, 0x3e, 0x15, 0x99, 0x6e, 0x45, 0x8f, 0x36, 0x13, 0xd0, 0xf1, 0x1d, 0x8c, 0x38, 0x7b, 0x2e, 0xae, 0xb4, 0x30, 0x2a, 0xee, 0xb0, 0x0d, 0x29, 0x16, 0x12, 0xbb,
            0x0c, 0x00,
        ];
        // RFC 8032, test 2: the one-byte message 0x72
        assert!(signed(&[0x72], &sig, &key));
        assert!(!signed(&[0x73], &sig, &key));
        assert!(!signed(&[0x72], &sig, &KEY));
        // and what the release job makes with openssl is what the release key in here accepts
        let hex = "9e25313c405baee88f5edf7d1c55c25673195f5a9180200d7a8e8f497d3d56c2e827fbf537cabea509310ce47a7384675da8ad87d3fed46569ab26575becde08";
        let sig: Vec<u8> = (0..64).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
        assert!(signed(b"dabforge release key check\n", &sig, &KEY));
        assert!(!signed(b"dabforge release key check", &sig, &KEY));
    }
}
