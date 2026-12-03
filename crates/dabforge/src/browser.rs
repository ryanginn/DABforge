//! A browser without a window that draws the looks made of a web page (`dabforge_sls::html`):
//! Chromium, started when the first such slide is wanted and again when it went away, one tab,
//! one slide after the other. It speaks the DevTools protocol over its WebSocket.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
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

struct Job {
    page: PathBuf,
    data: String,
    reply: mpsc::Sender<Result<RgbImage, String>>,
}

/// Lets the slides of looks made of a web page be drawn by Chromium at `program`.
pub fn install(program: PathBuf) {
    let (tx, rx) = mpsc::channel::<Job>();
    let started = std::thread::Builder::new().name("browser".into()).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let mut tab: Option<Tab> = None;
        while let Ok(job) = rx.recv() {
            let res = rt.block_on(async {
                if tab.is_none() {
                    tab = Some(Tab::open(&program).await?);
                }
                let t = tab.as_mut().ok_or("no browser")?;
                match tokio::time::timeout(Duration::from_secs(15), t.draw(&job.page, &job.data)).await {
                    Ok(r) => r,
                    Err(_) => Err("the page took longer than 15 s".to_string()),
                }
            });
            // a browser that failed is started anew for the next slide
            if res.as_ref().is_err_and(|e| e != "none") {
                tab = None;
            }
            let _ = job.reply.send(res);
        }
    });
    if started.is_err() {
        return;
    }
    let tx = std::sync::Mutex::new(tx);
    dabforge_sls::html::set_renderer(Box::new(move |page: &Path, data: &str| {
        let (reply, answer) = mpsc::channel();
        tx.lock().map_err(|_| "the browser is gone".to_string())?.send(Job { page: page.to_path_buf(), data: data.to_string(), reply }).map_err(|_| "the browser is gone".to_string())?;
        answer.recv_timeout(Duration::from_secs(60)).map_err(|_| "no answer from the browser".to_string())?
    }));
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
    async fn open(program: &Path) -> Result<Self, String> {
        let profile = std::env::temp_dir().join(format!("dabforge-chromium-{}", std::process::id()));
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
        // the page draws, its fonts and pictures are in, two frames more for the paint
        let script = format!(
            "(async () => {{ if (typeof window.render !== 'function') return 'the page has no render function'; \
             const r = await window.render({data}); if (r === false) return 'none'; \
             await document.fonts.ready; \
             await Promise.all([...document.images].map(i => i.decode().catch(() => null))); \
             await new Promise(f => requestAnimationFrame(() => requestAnimationFrame(f))); return 'ok'; }})()"
        );
        let r = self.call("Runtime.evaluate", json!({"expression": script, "awaitPromise": true, "returnByValue": true}), true).await?;
        if let Some(ex) = r.get("exceptionDetails") {
            let text = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("an error in the page");
            return Err(text.lines().next().unwrap_or(text).to_string());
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
}
