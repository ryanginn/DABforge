//! A browser without a window that draws the looks made of a web page (`dabforge_sls::html`):
//! Chromium, started when the first such slide is wanted and again when it went away, one tab,
//! one slide after the other. It speaks the DevTools protocol over its WebSocket. The slides on air
//! have one of their own; the look editor of the web UI gets another, started when it first
//! draws and closed when it has not drawn for a while, so that a page being written (one that
//! loops, say) never holds up a slide on air.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use image::RgbImage;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

/// The Chromium program: $DABFORGE_CHROMIUM, else the first of the usual names found.
pub fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DABFORGE_CHROMIUM").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let names = ["chromium-headless-shell", "chromium", "chromium-browser", "google-chrome", "headless-shell"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(["/usr/lib/chromium", "/headless-shell"].map(PathBuf::from)).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

/// What a page made of a slide: the picture, or why not ("none": its `render` returned false), and
/// what it wrote to its console (errors with the file and line they come from).
pub struct Drawn {
    pub picture: Result<RgbImage, String>,
    pub console: Vec<String>,
}

struct Job {
    page: PathBuf,
    data: String,
    reply: mpsc::Sender<Drawn>,
}

/// One Chromium in a thread of its own, drawing one slide after the other.
pub struct Browser {
    tx: Mutex<mpsc::Sender<Job>>,
}

impl Browser {
    /// `name` tells its profile folder from another one's; `idle`: the Chromium is closed after so
    /// long without a slide (and started anew for the next one).
    fn start(program: PathBuf, name: &'static str, idle: Option<Duration>) -> Option<Browser> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name(format!("browser-{name}"))
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                let mut tab: Option<Tab> = None;
                loop {
                    let job = match idle.filter(|_| tab.is_some()) {
                        Some(d) => match rx.recv_timeout(d) {
                            Ok(j) => j,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                tab = None;
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        },
                        None => match rx.recv() {
                            Ok(j) => j,
                            Err(_) => break,
                        },
                    };
                    let mut console = Vec::new();
                    let picture = rt.block_on(async {
                        if tab.is_none() {
                            tab = Some(Tab::open(&program, name).await?);
                        }
                        let t = tab.as_mut().ok_or("no browser")?;
                        let drawn = tokio::time::timeout(Duration::from_secs(15), t.draw(&job.page, &job.data)).await;
                        console = t.console(&job.page);
                        drawn.unwrap_or_else(|_| Err("the page took longer than 15 s".to_string()))
                    });
                    // a browser that failed is started anew for the next slide
                    if picture.as_ref().is_err_and(|e| e != "none") {
                        tab = None;
                    }
                    let _ = job.reply.send(Drawn { picture, console });
                }
            })
            .ok()?;
        Some(Browser { tx: Mutex::new(tx) })
    }

    /// The page `page` with the slide `data` (JSON), drawn by this browser.
    pub fn draw(&self, page: &Path, data: &str) -> Drawn {
        let failed = |e: &str| Drawn { picture: Err(e.to_string()), console: Vec::new() };
        let (reply, answer) = mpsc::channel();
        let sent = self.tx.lock().map_err(|_| ()).and_then(|tx| tx.send(Job { page: page.to_path_buf(), data: data.to_string(), reply }).map_err(|_| ()));
        if sent.is_err() {
            return failed("the browser is gone");
        }
        answer.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| failed("no answer from the browser"))
    }
}

/// Lets the slides of looks made of a web page be drawn by Chromium at `program`.
pub fn install(program: PathBuf) {
    let Some(b) = Browser::start(program, "slides", None) else { return };
    dabforge_sls::html::set_renderer(Box::new(move |page: &Path, data: &str| b.draw(page, data).picture));
}

/// The browser of the look editor: its own Chromium, started with the first slide it draws and
/// closed after three minutes without one. None: no Chromium here.
pub fn for_editor() -> Option<&'static Browser> {
    static EDITOR: OnceLock<Option<Browser>> = OnceLock::new();
    EDITOR.get_or_init(|| Browser::start(program()?, "editor", Some(Duration::from_secs(180)))).as_ref()
}

/// Where in the folder of looks a place the browser names is: "file:///…/looks/a/index.html:12:5"
/// as "a/index.html:12:5" (`base` the folder). Anything else as it is.
fn short(place: &str, base: &Path) -> String {
    let prefix = format!("file://{}/", base.display());
    place.strip_prefix(&prefix).unwrap_or(place).to_string()
}

/// The first place in the folder of looks a stack names: "a/index.html:12:5".
fn first_place(stack: &str, base: &Path) -> Option<String> {
    let at = stack.find("file://")?;
    let place: String = stack[at..].chars().take_while(|c| !c.is_whitespace() && *c != ')').collect();
    Some(short(&place, base))
}

/// The folder a page's own paths are counted from: the folder of looks it is in.
fn base_of(page: &Path) -> PathBuf {
    page.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default()
}

/// At most so many characters of a line of the console.
const LINE_MAX: usize = 400;

fn cut(text: &str) -> String {
    match text.char_indices().nth(LINE_MAX) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One tab of a Chromium of its own.
struct Tab {
    child: Child,
    profile: PathBuf,
    ws: Ws,
    session: String,
    next: u64,
    events: VecDeque<Value>,
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

impl Tab {
    async fn open(program: &Path, name: &str) -> Result<Self, String> {
        let profile = std::env::temp_dir().join(format!("dabforge-chromium-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        let mut child = Command::new(program)
            .args([
                "--headless",
                "--no-sandbox",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                "--disable-extensions",
                "--no-first-run",
                "--hide-scrollbars",
                "--mute-audio",
                "--allow-file-access-from-files",
                "--font-render-hinting=none",
                "--force-device-scale-factor=1",
                "--remote-debugging-port=0",
                "--window-size=320,240",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", program.display()))?;
        // it says where its DevTools listen on stderr; the rest of what it says is read and left
        let (url_tx, url_rx) = mpsc::channel();
        if let Some(err) = child.stderr.take() {
            let _ = std::thread::Builder::new().name("browser-log".into()).spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    if let Some(u) = line.split_once("DevTools listening on ").map(|(_, u)| u.trim().to_string()) {
                        let _ = url_tx.send(u);
                    }
                }
            });
        }
        let url = tokio::task::spawn_blocking(move || url_rx.recv_timeout(Duration::from_secs(20))).await.map_err(|e| e.to_string())?.map_err(|_| "the browser did not start".to_string())?;
        let (ws, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(|e| format!("DevTools: {e}"))?;
        let mut tab = Tab { child, profile, ws, session: String::new(), next: 0, events: VecDeque::new() };
        let target = tab.call("Target.createTarget", json!({"url": "about:blank"}), false).await?;
        let id = target["targetId"].as_str().ok_or("no tab")?.to_string();
        let attached = tab.call("Target.attachToTarget", json!({"targetId": id, "flatten": true}), false).await?;
        tab.session = attached["sessionId"].as_str().ok_or("no session")?.to_string();
        tab.call("Page.enable", json!({}), true).await?;
        // what the pages write to their console, and their errors
        tab.call("Runtime.enable", json!({}), true).await?;
        tab.call("Emulation.setDeviceMetricsOverride", json!({"width": dabforge_sls::W, "height": dabforge_sls::H, "deviceScaleFactor": 1, "mobile": false}), true).await?;
        Ok(tab)
    }

    async fn call(&mut self, method: &str, params: Value, in_tab: bool) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let mut msg = json!({"id": id, "method": method, "params": params});
        if in_tab {
            msg["sessionId"] = json!(self.session);
        }
        self.ws.send(Message::Text(msg.to_string().into())).await.map_err(|e| e.to_string())?;
        loop {
            let m = self.ws.next().await.ok_or("the browser went away")?.map_err(|e| e.to_string())?;
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(t.as_str()).map_err(|e| e.to_string())?;
            if v["id"].as_u64() == Some(id) {
                if let Some(e) = v.get("error") {
                    return Err(format!("{method}: {}", e["message"].as_str().unwrap_or("error")));
                }
                return Ok(v["result"].clone());
            }
            if v.get("method").is_some() {
                self.events.push_back(v);
                if self.events.len() > 200 {
                    self.events.pop_front();
                }
            }
        }
    }

    async fn event(&mut self, method: &str) -> Result<(), String> {
        loop {
            if let Some(i) = self.events.iter().position(|e| e["method"] == method) {
                self.events.remove(i);
                return Ok(());
            }
            let m = self.ws.next().await.ok_or("the browser went away")?.map_err(|e| e.to_string())?;
            if let Message::Text(t) = m {
                if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                    if v.get("method").is_some() {
                        self.events.push_back(v);
                    }
                }
            }
        }
    }

    /// The page with the slide's data: its picture, or "none" when it has no slide of that kind.
    async fn draw(&mut self, page: &Path, data: &str) -> Result<RgbImage, String> {
        let url = format!("file://{}", page.display().to_string().replace('%', "%25").replace(' ', "%20").replace('#', "%23"));
        self.events.clear();
        self.call("Page.navigate", json!({"url": url}), true).await?;
        self.event("Page.loadEventFired").await?;
        // the page draws, its fonts (those its text asks for, once laid out) and pictures are in, two
        // frames more for the paint
        let script = format!(
            "(async () => {{ if (typeof window.render !== 'function') return 'the page has no render function'; \
             const r = await window.render({data}); if (r === false) return 'none'; \
             void document.body.offsetHeight; await document.fonts.ready; \
             await Promise.all([...document.images].map(i => i.decode().catch(() => null))); \
             await new Promise(f => requestAnimationFrame(() => requestAnimationFrame(f))); return 'ok'; }})()"
        );
        let r = self.call("Runtime.evaluate", json!({"expression": script, "awaitPromise": true, "returnByValue": true}), true).await?;
        if let Some(ex) = r.get("exceptionDetails") {
            let text = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("an error in the page");
            let first = text.lines().next().unwrap_or(text);
            return Err(match first_place(text, &base_of(page)) {
                Some(at) => format!("{first} ({at})"),
                None => first.to_string(),
            });
        }
        match r["result"]["value"].as_str() {
            Some("ok") => {}
            Some(other) => return Err(other.to_string()),
            None => return Err("the page did not answer".into()),
        }
        let shot = self.call("Page.captureScreenshot", json!({"format": "png", "fromSurface": true, "captureBeyondViewport": false}), true).await?;
        let png = base64::engine::general_purpose::STANDARD.decode(shot["data"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
        image::load_from_memory(&png).map(|i| i.to_rgb8()).map_err(|e| e.to_string())
    }

    /// What the page of the last slide wrote to its console and the errors it threw, oldest first:
    /// "error: … (a/index.html:12:5)". Taken out of the events kept.
    fn console(&mut self, page: &Path) -> Vec<String> {
        let base = base_of(page);
        let mut out = Vec::new();
        for e in std::mem::take(&mut self.events) {
            let p = &e["params"];
            match e["method"].as_str() {
                Some("Runtime.consoleAPICalled") => {
                    let words: Vec<String> = p["args"]
                        .as_array()
                        .map(|a| {
                            a.iter().map(|v| v["value"].as_str().map(str::to_string).or_else(|| v["description"].as_str().map(str::to_string)).unwrap_or_else(|| v["value"].to_string())).collect()
                        })
                        .unwrap_or_default();
                    let frame = &p["stackTrace"]["callFrames"][0];
                    let at = frame["url"].as_str().filter(|u| !u.is_empty()).map(|u| format!(" ({}:{})", short(u, &base), frame["lineNumber"].as_u64().unwrap_or(0) + 1)).unwrap_or_default();
                    out.push(cut(&format!("{}: {}{at}", p["type"].as_str().unwrap_or("log"), words.join(" "))));
                }
                Some("Runtime.exceptionThrown") => {
                    let d = &p["exceptionDetails"];
                    let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("an error");
                    let first = text.lines().next().unwrap_or(text);
                    let at = d["url"]
                        .as_str()
                        .filter(|u| !u.is_empty())
                        .map(|u| format!("{}:{}:{}", short(u, &base), d["lineNumber"].as_u64().unwrap_or(0) + 1, d["columnNumber"].as_u64().unwrap_or(0) + 1))
                        .or_else(|| first_place(text, &base));
                    out.push(cut(&match at {
                        Some(at) => format!("error: {first} ({at})"),
                        None => format!("error: {first}"),
                    }));
                }
                _ => {}
            }
        }
        out
    }
}
