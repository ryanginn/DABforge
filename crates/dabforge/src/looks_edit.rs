//! The look editor of the web UI: the files of the folder of looks made of a web page
//! (docs/LOOKS.md) read, written, added and taken away over the API, and a slide drawn with the
//! files as they are being edited, before they are saved. What a save replaces is kept in the
//! folder's `.history` (the last versions of each file), what is taken away in its `.trash`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use image::RgbImage;
use serde_json::{json, Value};

use crate::auth::LoginName;
use crate::server::App;

/// Folders DABforge writes itself at every start: read only in the editor.
const WRITTEN_BY_DABFORGE: [&str; 2] = ["_fonts", "_lib"];
/// How many earlier versions of a file are kept.
const HISTORY: usize = 30;
/// The most files listed, or copied for a slide drawn from a draft.
const MAX_FILES: usize = 2000;
/// The largest file written.
pub const MAX_BYTES: usize = 8 << 20;
/// How many parts a path in the folder of looks has at most.
const MAX_DEPTH: usize = 4;

/// The examples of docs/looks a new look may start from, the simplest first: (id, page).
const EXAMPLES: [(&str, &str); 6] = [
    ("1-text", include_str!("../../../docs/looks/1-text/index.html")),
    ("2-cover", include_str!("../../../docs/looks/2-cover/index.html")),
    ("3-colours", include_str!("../../../docs/looks/3-colours/index.html")),
    ("4-clock", include_str!("../../../docs/looks/4-clock/index.html")),
    ("5-notice", include_str!("../../../docs/looks/5-notice/index.html")),
    ("6-canvas", include_str!("../../../docs/looks/6-canvas/index.html")),
];

/// What is between `<title>` and `</title>` of a page.
fn title_of(page: &str) -> Option<String> {
    page.split_once("<title>").and_then(|(_, r)| r.split_once("</title>")).map(|(t, _)| t.trim().to_string())
}

/// What is said of a page in its `<meta name="description">`.
fn about_of(page: &str) -> String {
    page.split_once("name=\"description\" content=\"").and_then(|(_, r)| r.split_once('"')).map(|(t, _)| t.to_string()).unwrap_or_default()
}

fn looks_dir() -> Result<&'static Path, String> {
    dabforge_sls::html::dir().ok_or_else(|| "no folder of looks".to_string())
}

/// A look's name: letters, digits, '-' and '_', not starting with '_'.
fn look_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.starts_with('_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A path inside the folder of looks as the editor names it ("mylook/index.html",
/// "_shared/draw.js"): a folder of letters, digits, '-' and '_' and in it a file, maybe in folders
/// of its own; parts of letters, digits, '-', '_' and '.', none starting with '.'.
fn rel(path: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 || parts.len() > MAX_DEPTH {
        return None;
    }
    let part_ok = |p: &&str| !p.is_empty() && p.len() <= 80 && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let top_ok = parts[0].chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    (top_ok && parts.iter().all(part_ok)).then(|| parts.iter().collect())
}

/// Whether the editor may write there: anywhere but into the folders DABforge writes itself.
fn writable(rel: &Path) -> bool {
    rel.components().next().is_some_and(|c| !WRITTEN_BY_DABFORGE.iter().any(|w| c.as_os_str() == *w))
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Files the editor shows as text.
fn is_text(path: &Path) -> bool {
    matches!(extension(path).as_str(), "html" | "htm" | "css" | "js" | "mjs" | "json" | "svg" | "txt" | "md" | "xml")
}

/// The type a file is served as: pictures as pictures, everything else as plain text, so that no
/// page of the folder ever runs in the web UI itself.
fn served_as(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ if is_text(path) => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Every file of the folder of looks (the hidden ones left out, and files at its top, which are
/// no part of a look): its path inside, its size; sorted.
fn files(dir: &Path) -> Vec<(String, u64)> {
    listed(dir, 2)
}

/// Every file under `dir` whose path has at least `parts` parts (the hidden ones left out), at most
/// `MAX_DEPTH` parts: its path inside, its size; sorted.
fn listed(dir: &Path, parts: usize) -> Vec<(String, u64)> {
    fn walk(d: &Path, at: &str, depth: usize, parts: usize, out: &mut Vec<(String, u64)>) {
        let Ok(entries) = std::fs::read_dir(d) else { return };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || out.len() >= MAX_FILES {
                continue;
            }
            let path = if at.is_empty() { name.clone() } else { format!("{at}/{name}") };
            match e.file_type() {
                Ok(t) if t.is_dir() && depth + 1 < MAX_DEPTH => walk(&e.path(), &path, depth + 1, parts, out),
                Ok(t) if t.is_file() && depth + 1 >= parts => out.push((path, e.metadata().map(|m| m.len()).unwrap_or(0))),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", 0, parts, &mut out);
    out
}

/// Writes `bytes` to `path` whole or not at all (a slide drawn meanwhile reads the old file or the
/// new one), the folders to it made.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = parent.join(format!(".{name}.{}.tmp", crate::auth::random_hex(4)));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Keeps what `rel` holds now in `.history/<rel>/<ms>` (when it is not `bytes` already), the last
/// `HISTORY` versions.
fn keep_old(dir: &Path, rel: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Ok(old) = std::fs::read(dir.join(rel)) else { return Ok(()) };
    if old == bytes {
        return Ok(());
    }
    let h = dir.join(".history").join(rel);
    std::fs::create_dir_all(&h)?;
    std::fs::write(h.join(now_ms().to_string()), old)?;
    let mut kept = versions(dir, rel);
    while kept.len() > HISTORY {
        if let Some((at, _)) = kept.pop() {
            let _ = std::fs::remove_file(h.join(at.to_string()));
        }
    }
    Ok(())
}

/// The versions of `rel` kept: (ms, size), the latest first.
fn versions(dir: &Path, rel: &Path) -> Vec<(u64, u64)> {
    let Ok(entries) = std::fs::read_dir(dir.join(".history").join(rel)) else { return Vec::new() };
    let mut v: Vec<(u64, u64)> = entries.filter_map(Result::ok).filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.metadata().ok()?.len()))).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v
}

/// Moves `rel` (a file or a folder) to `.trash/<ms>/<rel>`.
fn to_trash(dir: &Path, rel: &Path) -> std::io::Result<()> {
    let to = dir.join(".trash").join(now_ms().to_string()).join(rel);
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::rename(dir.join(rel), to)
}

/// The folder of looks again in a hidden folder beside its files (as links where the file system
/// has them), with the files being edited as they are now in place of the saved ones: what a slide
/// is drawn from before anything is saved.
fn draft(dir: &Path, edited: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    fn mirror(from: &Path, to: &Path, depth: usize, count: &mut usize) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let (src, dst) = (e.path(), to.join(&name));
            let t = e.file_type()?;
            if t.is_dir() && depth + 1 < MAX_DEPTH {
                mirror(&src, &dst, depth + 1, count)?;
            } else if t.is_file() {
                *count += 1;
                if *count > MAX_FILES {
                    return Err(std::io::Error::other("too many files in the folder of looks"));
                }
                if std::fs::hard_link(&src, &dst).is_err() {
                    std::fs::copy(&src, &dst)?;
                }
            }
        }
        Ok(())
    }
    // drafts a drawing left behind (the program ended meanwhile)
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.filter_map(Result::ok) {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(600));
            if e.file_name().to_string_lossy().starts_with(".draft-") && old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let d = dir.join(format!(".draft-{}", crate::auth::random_hex(6)));
    let made = mirror(dir, &d, 0, &mut 0).map_err(|e| e.to_string()).and_then(|_| {
        for (path, text) in edited {
            let r = rel(path).ok_or_else(|| format!("{path}: not a path of the folder of looks"))?;
            let to = d.join(&r);
            // a link to the saved file is taken away first: the saved file stays as it is
            let _ = std::fs::remove_file(&to);
            to.parent().map(std::fs::create_dir_all).transpose().map_err(|e| e.to_string())?;
            std::fs::write(&to, text).map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    match made {
        Ok(()) => Ok(d),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&d);
            Err(e)
        }
    }
}

fn bad(status: StatusCode, text: impl Into<String>) -> Response {
    (status, Json(json!({ "error": text.into() }))).into_response()
}

/// The looks of the folder and every file in it.
pub async fn list() -> Response {
    let Ok(dir) = looks_dir() else { return Json(json!({ "dir": false, "looks": [], "files": [] })).into_response() };
    let out = tokio::task::spawn_blocking(move || {
        let looks: Vec<Value> = dabforge_sls::html::looks().into_iter().map(|(id, name, about)| json!({ "id": id, "name": name, "about": about })).collect();
        let files: Vec<Value> = files(dir)
            .into_iter()
            .map(|(path, size)| {
                let p = Path::new(&path);
                json!({ "path": path, "size": size, "text": is_text(p), "readonly": !writable(p) })
            })
            .collect();
        let examples: Vec<Value> = EXAMPLES.iter().map(|(id, page)| json!({ "id": id, "name": title_of(page).unwrap_or_default(), "about": about_of(page) })).collect();
        json!({ "dir": true, "chromium": crate::browser::program().is_some(), "looks": looks, "files": files, "examples": examples })
    })
    .await
    .unwrap_or_default();
    Json(out).into_response()
}

/// A file of the folder of looks.
pub async fn get_file(UrlPath(path): UrlPath<String>) -> Response {
    let (Ok(dir), Some(r)) = (looks_dir(), rel(&path)) else { return bad(StatusCode::NOT_FOUND, "no such file") };
    match std::fs::read(dir.join(&r)) {
        Ok(bytes) => ([(header::CONTENT_TYPE, served_as(&r)), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes).into_response(),
        Err(_) => bad(StatusCode::NOT_FOUND, "no such file"),
    }
}

/// Saves a file (a new one, or over the one there, which is kept in `.history`). The looks that use
/// it draw their next slides with it.
pub async fn put_file(UrlPath(path): UrlPath<String>, Extension(LoginName(who)): Extension<LoginName>, body: Bytes) -> Response {
    let Ok(dir) = looks_dir() else { return bad(StatusCode::NOT_FOUND, "no folder of looks") };
    let Some(r) = rel(&path) else { return bad(StatusCode::UNPROCESSABLE_ENTITY, "a path of a folder and a file: letters, digits, - _ and ., nothing starting with .") };
    if !writable(&r) {
        return bad(StatusCode::FORBIDDEN, "DABforge writes this folder itself at every start");
    }
    if body.len() > MAX_BYTES {
        return bad(StatusCode::PAYLOAD_TOO_LARGE, "larger than 8 MB");
    }
    let saved = tokio::task::spawn_blocking(move || {
        keep_old(dir, &r, &body)?;
        write_whole(&dir.join(&r), &body)?;
        Ok::<usize, std::io::Error>(body.len())
    })
    .await;
    match saved {
        Ok(Ok(size)) => {
            crate::events::log("looks", format!("{path} saved{}", by(&who)));
            Json(json!({ "path": path, "size": size })).into_response()
        }
        Ok(Err(e)) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("not saved: {e}")),
        Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("not saved: {e}")),
    }
}

fn by(who: &str) -> String {
    if who.is_empty() {
        String::new()
    } else {
        format!(" by {who}")
    }
}

/// Takes a file away (into `.trash`).
pub async fn delete_file(UrlPath(path): UrlPath<String>, Extension(LoginName(who)): Extension<LoginName>) -> Response {
    let Ok(dir) = looks_dir() else { return bad(StatusCode::NOT_FOUND, "no folder of looks") };
    let Some(r) = rel(&path) else { return bad(StatusCode::NOT_FOUND, "no such file") };
    if !writable(&r) {
        return bad(StatusCode::FORBIDDEN, "DABforge writes this folder itself at every start");
    }
    if !dir.join(&r).is_file() {
        return bad(StatusCode::NOT_FOUND, "no such file");
    }
    match to_trash(dir, &r) {
        Ok(()) => {
            crate::events::log("looks", format!("{path} taken away{} (kept in .trash)", by(&who)));
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("not taken away: {e}")),
    }
}

/// Takes a whole folder away (a look, or a folder the looks share), into `.trash`.
pub async fn delete_folder(UrlPath(name): UrlPath<String>, Extension(LoginName(who)): Extension<LoginName>) -> Response {
    let Ok(dir) = looks_dir() else { return bad(StatusCode::NOT_FOUND, "no folder of looks") };
    let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok || !dir.join(&name).is_dir() {
        return bad(StatusCode::NOT_FOUND, "no such folder");
    }
    if WRITTEN_BY_DABFORGE.contains(&name.as_str()) {
        return bad(StatusCode::FORBIDDEN, "DABforge writes this folder itself at every start");
    }
    match to_trash(dir, Path::new(&name)) {
        Ok(()) => {
            crate::events::log("looks", format!("folder {name} taken away{} (kept in .trash)", by(&who)));
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => bad(StatusCode::INTERNAL_SERVER_ERROR, format!("not taken away: {e}")),
    }
}

#[derive(serde::Deserialize)]
pub struct NewLook {
    id: String,
    /// "example:<id>": an example of docs/looks (empty: the first one); else a look of the folder
    #[serde(default)]
    from: String,
}

/// The `<title>` of a page set to `title`.
fn titled(page: &str, title: &str) -> String {
    match page.split_once("<title>").and_then(|(a, rest)| rest.split_once("</title>").map(|(_, b)| (a, b))) {
        Some((a, b)) => format!("{a}<title>{title}</title>{b}"),
        None => page.to_string(),
    }
}

/// A new look: the example, or a copy of a look of the folder.
pub async fn new_look(Extension(LoginName(who)): Extension<LoginName>, Json(n): Json<NewLook>) -> Response {
    let Ok(dir) = looks_dir() else { return bad(StatusCode::NOT_FOUND, "no folder of looks") };
    if !look_name(&n.id) {
        return bad(StatusCode::UNPROCESSABLE_ENTITY, "a name of letters, digits, - and _, not starting with _");
    }
    let to = dir.join(&n.id);
    if to.exists() {
        return bad(StatusCode::CONFLICT, format!("{} is there already", n.id));
    }
    let example = if n.from.is_empty() { Some(EXAMPLES[0].1) } else { n.from.strip_prefix("example:").map(|e| EXAMPLES.iter().find(|x| x.0 == e).map(|x| x.1).unwrap_or(EXAMPLES[0].1)) };
    let made = if let Some(page) = example {
        write_whole(&to.join("index.html"), titled(page, &n.id).as_bytes()).map_err(|e| e.to_string())
    } else if look_name(&n.from) && dir.join(&n.from).join("index.html").is_file() {
        let from = dir.join(&n.from);
        let mut copied = Ok(());
        for (inner, _) in listed(&from, 1) {
            let r = std::fs::read(from.join(&inner)).and_then(|b| {
                let b = if inner == "index.html" {
                    let page = String::from_utf8_lossy(&b);
                    let title = title_of(&page).unwrap_or_else(|| n.from.clone());
                    titled(&page, &format!("{title} (copy)")).into_bytes()
                } else {
                    b
                };
                write_whole(&to.join(&inner), &b)
            });
            if let Err(e) = r {
                copied = Err(e.to_string());
                break;
            }
        }
        copied
    } else {
        Err(format!("no look {}", n.from))
    };
    match made {
        Ok(()) => {
            crate::events::log("looks", format!("look {} made from {}{}", n.id, if n.from.is_empty() { EXAMPLES[0].0 } else { n.from.trim_start_matches("example:") }, by(&who)));
            Json(json!({ "id": n.id, "page": format!("{}/index.html", n.id) })).into_response()
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&to);
            bad(StatusCode::UNPROCESSABLE_ENTITY, e)
        }
    }
}

#[derive(serde::Deserialize)]
pub struct HistoryReq {
    path: String,
    /// a version (ms): its content; none: the list
    #[serde(default)]
    at: Option<u64>,
}

/// The earlier versions of a file kept, or one of them.
pub async fn history(Query(q): Query<HistoryReq>) -> Response {
    let (Ok(dir), Some(r)) = (looks_dir(), rel(&q.path)) else { return bad(StatusCode::NOT_FOUND, "no such file") };
    match q.at {
        None => Json(json!(versions(dir, &r).into_iter().map(|(at, size)| json!({ "at": at, "size": size })).collect::<Vec<_>>())).into_response(),
        Some(at) => match std::fs::read(dir.join(".history").join(&r).join(at.to_string())) {
            Ok(bytes) => ([(header::CONTENT_TYPE, served_as(&r)), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes).into_response(),
            Err(_) => bad(StatusCode::NOT_FOUND, "no such version"),
        },
    }
}

#[derive(serde::Deserialize)]
pub struct PreviewReq {
    look: String,
    /// files being edited, as they are now (path in the folder -> text)
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// "song", "station" or "notice"
    #[serde(default)]
    kind: String,
    /// the station whose settings, logos and song of now the slide shows
    #[serde(default)]
    station: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    title: String,
    /// with a cover (the song's of now, else a made-up one)
    #[serde(default)]
    cover: bool,
    /// which of the station's notices
    #[serde(default)]
    notice: usize,
}

/// What a page gets, to be read: pictures ("data:" addresses) as their kind and size.
fn shortened(v: &Value) -> Value {
    match v {
        Value::String(s) if s.starts_with("data:") && s.len() > 64 => {
            let kind = s.split_once(';').map_or("data:", |(k, _)| k);
            Value::from(format!("{kind};base64,… ({} kB)", s.len() * 3 / 4 / 1024))
        }
        Value::Array(a) => Value::Array(a.iter().map(shortened).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), shortened(v))).collect()),
        other => other.clone(),
    }
}

/// A picture to stand for a cover where the station has none now.
fn sample_cover() -> RgbImage {
    RgbImage::from_fn(300, 300, |x, y| {
        let t = (x + y) as f32 / 598.0;
        let (dx, dy) = (x as f32 - 196.0, y as f32 - 112.0);
        let disc = if dx * dx + dy * dy < 4900.0 { 70.0 } else { 0.0 };
        let mix = |a: f32, b: f32| (a + (b - a) * t + disc).min(255.0) as u8;
        image::Rgb([mix(236.0, 34.0), mix(98.0, 48.0), mix(64.0, 150.0)])
    })
}

/// A slide of a look drawn from the files as they are being edited, with a station's settings: the
/// picture as it would go on air (JPEG within the station's limit), what the page wrote to its
/// console, or why there is no picture.
pub async fn preview(State(app): State<Arc<App>>, Json(r): Json<PreviewReq>) -> Response {
    let Ok(dir) = looks_dir() else { return bad(StatusCode::NOT_FOUND, "no folder of looks") };
    if !look_name(&r.look) {
        return bad(StatusCode::UNPROCESSABLE_ENTITY, "no such look");
    }
    let Some(browser) = crate::browser::for_editor() else {
        return Json(json!({ "error": "no Chromium here to draw looks made of a web page (docs/LOOKS.md, What it needs)" })).into_response();
    };
    let cfg = crate::server::saved_config(&app).upgraded();
    let vars = cfg.vars_of(&r.station);
    let station = cfg.stations.iter().find(|s| s.id == r.station);
    let sls = dabforge_config::vars::expanded(&station.and_then(|s| s.sls.clone()).unwrap_or_default(), &vars);
    let name = station.map(|s| s.label.clone()).unwrap_or_default();
    let run = app.run();
    let (cover, item) = run
        .outputs
        .iter()
        .find(|o| o.source == r.station)
        .map(|o| {
            let st = o.status.lock();
            (st.cover.clone(), st.item.clone())
        })
        .unwrap_or((None, None));
    // the quality of its slides on air: what the smallest PAD of the station gives
    let pad_quality = run.config.sources.iter().find(|s| s.id == r.station).and_then(|s| {
        s.outputs
            .iter()
            .filter(|o| o.pad_len > 0)
            .map(|o| dabforge_sls::slide_jpeg(usize::from(o.pad_len), dabforge_config::frames_per_second(o.codec.resolved(o.bitrate), o.sample_rate) as f32))
            .min_by_key(|a| (a.quality, a.bytes))
    });
    drop(run);
    let out = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let mut style = dabforge_sls::Style::of(&sls);
        style.kind = r.look.clone();
        let assets = dabforge_sls::Assets::load(&sls);
        let cover: Option<RgbImage> = r.cover.then(|| cover.map(|c| c.as_ref().clone()).unwrap_or_else(sample_cover));
        let song = item.filter(|i| i.is_song());
        let (artist, title) = match (&song, r.artist.is_empty() && r.title.is_empty()) {
            (Some(i), true) => (i.artist.clone(), i.title.clone()),
            (_, true) => ("Artist Name".to_string(), "Song Title".to_string()),
            _ => (r.artist.clone(), r.title.clone()),
        };
        let extra = dabforge_sls::Extra {
            next: song.as_ref().and_then(|i| i.next.clone()).or_else(|| Some(("Next Artist".into(), "The Song After".into()))),
            recent: cover.iter().cloned().cycle().take(3).collect(),
            clock: Some(dabforge_content::local_clock()),
            station: name.clone(),
        };
        let notices = sls.all_notices();
        let sample = dabforge_config::Notice {
            label: "Call us".into(),
            headline: "The studio line".into(),
            line: "Talk to us on air".into(),
            big: "000 000 000".into(),
            icon: Some("phone".into()),
            ..Default::default()
        };
        let data = match r.kind.as_str() {
            "notice" => dabforge_sls::html::data("notice", &style, &assets, "", "", None, None, Some(notices.get(r.notice).unwrap_or(&sample))),
            "station" => {
                let line = if r.title.is_empty() { "The morning show".to_string() } else { r.title.clone() };
                dabforge_sls::html::data("station", &style, &assets, "", &line, None, Some(&extra), None)
            }
            _ => dabforge_sls::html::data("song", &style, &assets, &artist, &title, cover.as_ref(), Some(&extra), None),
        };
        let shown = shortened(&data);
        let d = match draft(dir, &r.files) {
            Ok(d) => d,
            Err(e) => return json!({ "error": e }),
        };
        let page = d.join(&r.look).join("index.html");
        let drawn = if page.is_file() { browser.draw(&page, &data.to_string()) } else { crate::browser::Drawn { picture: Err(format!("{}/index.html is not there", r.look)), console: Vec::new() } };
        let _ = std::fs::remove_dir_all(&d);
        let ms = started.elapsed().as_millis() as u64;
        match drawn.picture {
            Ok(img) => {
                let img = if img.dimensions() == (dabforge_sls::W, dabforge_sls::H) { img } else { dabforge_sls::draw::crop_to(&img, dabforge_sls::W, dabforge_sls::H) };
                let max = sls.max_bytes.unwrap_or(50_000);
                let aim = pad_quality.unwrap_or(dabforge_sls::SlideJpeg { quality: 90, bytes: 30_000 });
                let jpeg = dabforge_sls::encode_jpeg_at(&img, max, aim);
                // the slide as the page drew it, before the JPEG: to see what the compression takes
                let mut png = std::io::Cursor::new(Vec::new());
                let _ = img.write_to(&mut png, image::ImageFormat::Png);
                use base64::Engine;
                json!({
                    "image": format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&jpeg)),
                    "drawn": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.get_ref())),
                    "bytes": jpeg.len(), "max_bytes": max, "quality": aim.quality, "aim_bytes": aim.bytes, "ms": ms, "console": drawn.console, "slide": shown,
                })
            }
            Err(e) if e == "none" => json!({ "none": true, "ms": ms, "console": drawn.console, "slide": shown }),
            Err(e) => json!({ "error": e, "ms": ms, "console": drawn.console, "slide": shown }),
        }
    })
    .await
    .unwrap_or_else(|e| json!({ "error": e.to_string() }));
    Json(out).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_the_editor_may_name() {
        assert_eq!(rel("mylook/index.html"), Some(PathBuf::from("mylook/index.html")));
        assert_eq!(rel("_house/house.js"), Some(PathBuf::from("_house/house.js")));
        assert_eq!(rel("mylook/img/bg.png"), Some(PathBuf::from("mylook/img/bg.png")));
        for no in ["index.html", "../etc/passwd", "a/../b", "a/./b", "a/.hidden", ".draft-1/a/index.html", "a//b", "a/b c", "a.b/index.html", "/abs/x", "a/b/c/d/e", "a\\b/c"] {
            assert_eq!(rel(no), None, "{no}");
        }
        assert!(writable(Path::new("_house/house.js")) && writable(Path::new("a/index.html")));
        assert!(!writable(Path::new("_fonts/fonts.css")) && !writable(Path::new("_lib/dabforge.js")));
        assert!(look_name("my-look_2") && !look_name("_shared") && !look_name("a.b") && !look_name(""));
    }

    #[test]
    fn served_as_text_never_as_a_page() {
        assert_eq!(served_as(Path::new("a/index.html")), "text/plain; charset=utf-8");
        assert_eq!(served_as(Path::new("a/logo.svg")), "text/plain; charset=utf-8");
        assert_eq!(served_as(Path::new("a/bg.PNG")), "image/png");
        assert_eq!(served_as(Path::new("a/font.ttf")), "application/octet-stream");
    }

    #[test]
    fn saves_keep_the_old_versions_and_drafts_leave_the_saved_files() {
        let dir = std::env::temp_dir().join(format!("dabforge-looks-test-{}", crate::auth::random_hex(4)));
        let page = Path::new("one/index.html");
        write_whole(&dir.join(page), b"v1").unwrap();
        write_whole(&dir.join("_shared/x.js"), b"shared").unwrap();
        for v in 2..=(HISTORY + 3) {
            let text = format!("v{v}");
            keep_old(&dir, page, text.as_bytes()).unwrap();
            write_whole(&dir.join(page), text.as_bytes()).unwrap();
            // a few ms apart: versions are named by the time
            std::thread::sleep(Duration::from_millis(2));
        }
        let kept = versions(&dir, page);
        assert_eq!(kept.len(), HISTORY);
        let latest = std::fs::read_to_string(dir.join(".history").join(page).join(kept[0].0.to_string())).unwrap();
        assert_eq!(latest, format!("v{}", HISTORY + 2));
        // the same content again: no version more
        keep_old(&dir, page, format!("v{}", HISTORY + 3).as_bytes()).unwrap();
        assert_eq!(versions(&dir, page).len(), HISTORY);

        let edited = BTreeMap::from([("one/index.html".to_string(), "draft".to_string())]);
        let d = draft(&dir, &edited).unwrap();
        assert_eq!(std::fs::read_to_string(d.join(page)).unwrap(), "draft");
        assert_eq!(std::fs::read_to_string(d.join("_shared/x.js")).unwrap(), "shared");
        assert_eq!(std::fs::read_to_string(dir.join(page)).unwrap(), format!("v{}", HISTORY + 3), "the saved file is untouched");
        // hidden folders (drafts, history, trash) are neither listed nor copied
        assert!(!d.join(".history").exists());
        assert_eq!(files(&dir).into_iter().map(|f| f.0).collect::<Vec<_>>(), ["_shared/x.js", "one/index.html"]);
        assert!(draft(&dir, &BTreeMap::from([("../x/index.html".to_string(), String::new())])).is_err());
        std::fs::remove_dir_all(&d).unwrap();

        to_trash(&dir, Path::new("_shared")).unwrap();
        assert_eq!(files(&dir).into_iter().map(|f| f.0).collect::<Vec<_>>(), ["one/index.html"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_look_gets_its_own_title() {
        for (id, page) in EXAMPLES {
            assert!(title_of(page).is_some_and(|t| t.starts_with("Example")) && !about_of(page).is_empty(), "{id}");
            assert!(titled(page, "mine").contains("<title>mine</title>"), "{id}");
        }
        assert_eq!(titled("<p>no title</p>", "x"), "<p>no title</p>");
    }

    #[test]
    fn pictures_shown_short() {
        let long = format!("data:image/jpeg;base64,{}", "A".repeat(4096));
        let v = shortened(&json!({ "cover": long, "recent": [long], "artist": "data:x" }));
        assert_eq!(v["cover"], "data:image/jpeg;base64,… (3 kB)");
        assert_eq!(v["recent"][0], v["cover"]);
        assert_eq!(v["artist"], "data:x");
    }
}
