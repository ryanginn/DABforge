//! Listening: MagicDAB (the receiver beside DABforge) under `/listen/` of DABforge's own address and
//! login. Requests go on to it with the prefix taken off; the secret that makes a connection the
//! admin's there is added only for those logged in here (and never taken from a browser). Its
//! WebSockets (the live page, the sound) are relayed message by message.

use std::io::Read;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite;

use crate::server::App;

/// Where MagicDAB answers and the secret it takes for the admin.
#[derive(Clone)]
pub struct Listen {
    /// "http://127.0.0.1:9091"
    pub base: String,
    pub token: String,
}

const TOKEN_HEADER: &str = "x-magicdab-proxy-token";

/// Headers that belong to one connection, not to the request behind it.
const HOP: [&str; 9] = ["connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade", "host"];

/// `/listen` without the slash: the page needs it for its relative addresses.
pub async fn redirect() -> Response {
    (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, "/listen/")]).into_response()
}

fn host_of(headers: &HeaderMap) -> String {
    headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_string()
}

/// Whether the request may act as the admin of MagicDAB: anyone when DABforge asks for no login,
/// else an admin or editor logged in here.
fn trusted(app: &App, req: &Request) -> bool {
    let run = app.run();
    if run.config.web.users.is_empty() && run.config.web.tokens.is_empty() {
        return true;
    }
    app.auth.who(app, req).is_some_and(|w| matches!(w.role, dabforge_config::Role::Admin | dabforge_config::Role::Editor))
}

pub async fn proxy(State(app): State<Arc<App>>, req: Request) -> Response {
    let Some(listen) = app.run().listen.clone() else {
        return (StatusCode::NOT_FOUND, "Listening is not set up: switch MagicDAB on in the settings.").into_response();
    };
    let trusted = trusted(&app, &req);
    let path = req.uri().path().strip_prefix("/listen").unwrap_or("/").to_string();
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let target = format!("{}{}{}", listen.base, if path.is_empty() { "/" } else { &path }, query);
    let host = host_of(req.headers());
    let is_ws = req.headers().get(header::UPGRADE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if is_ws {
        // a page of another site must not open a socket here with a visitor's login
        let origin = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()).map(str::to_string);
        if let Some(o) = &origin {
            let origin_host = o.split("://").nth(1).unwrap_or(o);
            if origin_host != host {
                return (StatusCode::FORBIDDEN, "another origin").into_response();
            }
        }
        let protocols = req.headers().get(header::SEC_WEBSOCKET_PROTOCOL).and_then(|v| v.to_str().ok()).map(str::to_string);
        let (mut parts, _) = req.into_parts();
        let Ok(up) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let up = match &protocols {
            Some(p) => up.protocols(p.split(',').map(|s| s.trim().to_string()).collect::<Vec<_>>()),
            None => up,
        };
        let url = target.replacen("http", "ws", 1);
        return up.on_upgrade(move |socket| relay(socket, url, listen, trusted, host, origin, protocols));
    }
    let method = req.method().clone();
    let headers = req.headers().clone();
    let body = match axum::body::to_bytes(req.into_body(), 32 << 20).await {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    // the answer comes in a thread of its own and is passed on as it arrives (a sound stream never ends)
    let (head_tx, head_rx) = tokio::sync::oneshot::channel::<Result<(u16, Vec<(String, String)>), String>>();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(5)).redirects(0).build();
        let mut r = agent.request(method.as_str(), &target);
        for (k, v) in &headers {
            let name = k.as_str();
            if HOP.contains(&name) || name == TOKEN_HEADER || name == "content-length" {
                continue;
            }
            if let Ok(v) = v.to_str() {
                r = r.set(name, v);
            }
        }
        r = r.set("x-forwarded-host", &host).set("x-forwarded-prefix", "/listen");
        if trusted {
            r = r.set(TOKEN_HEADER, &listen.token);
        }
        let res = if method == Method::GET || method == Method::HEAD { r.call() } else { r.send_bytes(&body) };
        let res = match res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => {
                let _ = head_tx.send(Err(e.to_string()));
                return;
            }
        };
        let head: Vec<(String, String)> =
            res.headers_names().into_iter().filter(|n| !HOP.contains(&n.as_str()) && n != "content-length").filter_map(|n| res.header(&n).map(|v| (n.clone(), v.to_string()))).collect();
        if head_tx.send(Ok((res.status(), head))).is_err() {
            return;
        }
        let mut reader = res.into_reader();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.blocking_send(Ok(Bytes::copy_from_slice(&buf[..n]))).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    match head_rx.await {
        Ok(Ok((status, head))) => {
            let mut out = Response::new(Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) })));
            *out.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
            for (k, v) in head {
                if let (Ok(name), Ok(value)) = (header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                    out.headers_mut().append(name, value);
                }
            }
            out
        }
        _ => (StatusCode::BAD_GATEWAY, "MagicDAB does not answer yet. It starts a few seconds after DABforge.").into_response(),
    }
}

/// Both ways between the browser's socket and MagicDAB's, until one side closes.
async fn relay(browser: WebSocket, url: String, listen: Listen, trusted: bool, host: String, origin: Option<String>, protocols: Option<String>) {
    use tungstenite::client::IntoClientRequest;
    let Ok(mut request) = url.into_client_request() else { return };
    let h = request.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&host) {
        h.insert("x-forwarded-host", v);
    }
    if let Some(v) = origin.and_then(|o| HeaderValue::from_str(&o).ok()) {
        h.insert(header::ORIGIN, v);
    }
    if let Some(v) = protocols.and_then(|p| HeaderValue::from_str(&p).ok()) {
        h.insert(header::SEC_WEBSOCKET_PROTOCOL, v);
    }
    if trusted {
        if let Ok(v) = HeaderValue::from_str(&listen.token) {
            h.insert(TOKEN_HEADER, v);
        }
    }
    let Ok((upstream, _)) = tokio_tungstenite::connect_async(request).await else { return };
    let (mut up_tx, mut up_rx) = upstream.split();
    let (mut br_tx, mut br_rx) = browser.split();
    let to_upstream = async {
        while let Some(Ok(m)) = br_rx.next().await {
            let m = match m {
                Message::Text(t) => tungstenite::Message::Text(t.as_str().into()),
                Message::Binary(b) => tungstenite::Message::Binary(b),
                Message::Ping(b) => tungstenite::Message::Ping(b),
                Message::Pong(b) => tungstenite::Message::Pong(b),
                Message::Close(_) => break,
            };
            if up_tx.send(m).await.is_err() {
                break;
            }
        }
        let _ = up_tx.close().await;
    };
    let to_browser = async {
        while let Some(Ok(m)) = up_rx.next().await {
            let m = match m {
                tungstenite::Message::Text(t) => Message::Text(t.as_str().into()),
                tungstenite::Message::Binary(b) => Message::Binary(b),
                tungstenite::Message::Ping(b) => Message::Ping(b),
                tungstenite::Message::Pong(b) => Message::Pong(b),
                tungstenite::Message::Close(_) => break,
                tungstenite::Message::Frame(_) => continue,
            };
            if br_tx.send(m).await.is_err() {
                break;
            }
        }
        let _ = br_tx.close().await;
    };
    tokio::select! {
        _ = to_upstream => {}
        _ = to_browser => {}
    }
}

/// Tells MagicDAB which mux is on which of its channels (EDI over TCP), again and again: it may
/// start later than DABforge or lose the list. After a change of the config, at once.
pub fn keep_sources(app: Arc<App>) {
    let _ = std::thread::Builder::new().name("listen-sources".into()).spawn(move || {
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(5)).build();
        // what it was told last (where it answers, the mux of every channel), and when to tell it again
        type Told = (String, Vec<(String, String, String)>);
        let mut told: Option<Told> = None;
        let mut again = std::time::Instant::now();
        while !app.stop.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let run = app.run();
            let (Some(listen), maps) = (run.listen.clone(), run.listen_maps.clone()) else {
                told = None;
                continue;
            };
            drop(run);
            let now = (listen.base.clone(), maps.clone());
            let fresh = told.as_ref() != Some(&now);
            if !fresh && std::time::Instant::now() < again {
                continue;
            }
            let mut ok = true;
            for (channel, url, _) in &maps {
                let r = agent.put(&format!("{}/api/v1/sources/{channel}", listen.base)).set(TOKEN_HEADER, &listen.token).send_json(serde_json::json!({ "url": url }));
                ok &= r.is_ok();
            }
            if ok && fresh && !maps.is_empty() {
                eprintln!("listening: MagicDAB has {} mux(es): {}", maps.len(), maps.iter().map(|(c, _, what)| format!("{what} on {c}")).collect::<Vec<_>>().join(", "));
                // channels the config no longer names go: their muxes are on other channels now, or gone
                let had = agent.get(&format!("{}/api/v1/sources", listen.base)).set(TOKEN_HEADER, &listen.token).call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok());
                for old in had.as_ref().and_then(|v| v.as_array()).into_iter().flatten().filter_map(|s| s["channel"].as_str()) {
                    if !maps.iter().any(|(c, _, _)| c == old) {
                        let _ = agent.delete(&format!("{}/api/v1/sources/{old}", listen.base)).set(TOKEN_HEADER, &listen.token).call();
                    }
                }
                // a receiver without a tuner hears nothing off our channels: put it on the first of
                // them, unless it is on one of them already (someone listens there)
                let on = agent.get(&format!("{}/api/v1/status", listen.base)).set(TOKEN_HEADER, &listen.token).call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok());
                let main = on.as_ref().and_then(|v| v["mainChannel"].as_str()).unwrap_or("");
                if !maps.iter().any(|(c, _, _)| c == main) {
                    let _ = agent.post(&format!("{}/api/v1/tune", listen.base)).set(TOKEN_HEADER, &listen.token).send_json(serde_json::json!({ "channel": maps[0].0 }));
                }
            }
            told = ok.then_some(now);
            // soon again while it does not answer, seldom once it has the list
            again = std::time::Instant::now() + std::time::Duration::from_secs(if ok { 120 } else { 5 });
        }
    });
}

/// Whether MagicDAB answers, and which mux is on which channel there.
pub async fn status(State(app): State<Arc<App>>) -> axum::Json<serde_json::Value> {
    let run = app.run();
    let Some(listen) = run.listen.clone() else { return axum::Json(serde_json::json!({ "set": false, "up": false, "channels": {} })) };
    let maps = run.listen_maps.clone();
    drop(run);
    let up =
        tokio::task::spawn_blocking(move || ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(2)).build().get(&format!("{}/ping", listen.base)).call().is_ok()).await.unwrap_or(false);
    let channels: serde_json::Map<String, serde_json::Value> = maps.iter().map(|(ch, _, what)| (what.clone(), serde_json::Value::String(ch.clone()))).collect();
    axum::Json(serde_json::json!({ "set": true, "up": up, "channels": channels }))
}
