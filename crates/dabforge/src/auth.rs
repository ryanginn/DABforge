//! Logins of the web UI and API tokens. Without users in the config everything is open (the default
//! listen address is local then). Sessions live in memory for 30 days; passwords are bcrypt. With
//! `web.basic_auth` the browser asks for the login itself and nothing is served without it.
//!
//! A login that was found right is kept by name; what it may do is read from the running config at
//! every request, so a user taken out, a changed role or a new password counts from the moment
//! the config is applied. A request that changes something, and every WebSocket, is refused when
//! a page of another site sent it: the browser would attach the visitor's login to it, or reach
//! a panel without logins on the visitor's own machine.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use dabforge_config::Role;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::server::App;

#[derive(Clone, Debug)]
pub struct Who {
    pub name: String,
    pub role: Role,
    pub sources: Vec<String>,
}

/// Put on every request the guard lets through: whether the one asking is an admin (anyone is,
/// when no logins are set up). Secrets of the config are shown to admins only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IsAdmin(pub bool);

/// The name of the login a request came with (empty when no logins are set up).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoginName(pub String);

/// A login that was found right: whose it is, and the password hash it was checked against.
#[derive(Clone)]
struct Held {
    name: String,
    hash: String,
}

impl Held {
    fn of(u: &dabforge_config::User) -> Self {
        Self { name: u.name.clone(), hash: u.password.clone() }
    }

    /// What this login may do by the config given: nothing when the user is gone or has
    /// another password since.
    fn who(&self, users: &[dabforge_config::User]) -> Option<Who> {
        let u = users.iter().find(|u| u.name == self.name && u.password == self.hash)?;
        Some(Who { name: u.name.clone(), role: u.role, sources: u.sources.clone() })
    }
}

#[derive(Default)]
pub struct Auth {
    sessions: Mutex<HashMap<String, (Held, Instant)>>,
    /// failed logins per network
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    /// logins the browser sent by itself (HTTP Basic) that were found right: by the hash of
    /// what it sent, good for an hour before the password is looked at again
    basic: Mutex<HashMap<String, (Held, Instant)>>,
}

/// The login kept under `key`, as long as it is not too old.
fn held(kept: &Mutex<HashMap<String, (Held, Instant)>>, key: &str) -> Option<Held> {
    let mut k = kept.lock();
    match k.get(key) {
        Some((h, until)) if Instant::now() < *until => Some(h.clone()),
        Some(_) => {
            k.remove(key);
            None
        }
        None => None,
    }
}

/// Whether a page of another site sent this request. Looked at for what changes something and
/// for WebSockets: the site the request came from (Origin) must be the address it was sent to
/// (Host, or what a proxy in front passes as X-Forwarded-Host). Scripts and playouts send no
/// Origin and pass.
fn foreign(req: &Request<Body>) -> bool {
    let text = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
    let socket = text("upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) && !socket {
        return false;
    }
    if text("sec-fetch-site").is_some_and(|v| v.eq_ignore_ascii_case("cross-site")) {
        return true;
    }
    let Some(origin) = text("origin") else { return false };
    let from = origin.split_once("://").map_or(origin, |(_, host)| host).trim_end_matches('/');
    let here = [text("host"), req.uri().authority().map(|a| a.as_str())].into_iter().flatten();
    let passed_on = text("x-forwarded-host").into_iter().flat_map(|v| v.split(','));
    !here.chain(passed_on).any(|h| h.trim().eq_ignore_ascii_case(from))
}

/// How long a login sent by the browser itself counts without its password being checked anew.
const BASIC_FOR: Duration = Duration::from_secs(3600);

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The header a browser sends for HTTP Basic, and the name and password in it.
fn basic(req: &Request<Body>) -> Option<(String, String, String)> {
    let h = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    let b = h.strip_prefix("Basic ").or_else(|| h.strip_prefix("basic "))?.trim();
    let text = String::from_utf8(base64(b)?).ok()?;
    let (name, password) = text.split_once(':')?;
    Some((sha256_hex(h), name.to_string(), password.to_string()))
}

fn network(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::getrandom(&mut b).expect("random");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|x| format!("{x:02x}")).collect()
}

const SESSION: Duration = Duration::from_secs(30 * 86400);
const COOKIE: &str = "dabforge_session";

fn cookie(req: &Request<Body>) -> Option<String> {
    let h = req.headers().get(header::COOKIE)?.to_str().ok()?;
    h.split(';').map(str::trim).find_map(|c| c.strip_prefix(&format!("{COOKIE}=")).map(str::to_string))
}

fn bearer(req: &Request<Body>) -> Option<String> {
    let h = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    h.strip_prefix("Bearer ").map(|t| t.trim().to_string())
}

impl Auth {
    pub fn who(&self, app: &App, req: &Request<Body>) -> Option<Who> {
        let run = app.run();
        let web = &run.config.web;
        if let Some(t) = cookie(req).or_else(|| bearer(req)) {
            if let Some(h) = held(&self.sessions, &t) {
                match h.who(&web.users) {
                    Some(w) => return Some(w),
                    // the user is gone or has another password: the session ends
                    None => drop(self.sessions.lock().remove(&t)),
                }
            }
            let h = sha256_hex(&t);
            if let Some(tok) = web.tokens.iter().find(|x| x.sha256.eq_ignore_ascii_case(&h)) {
                return Some(Who { name: tok.name.clone(), role: tok.role, sources: tok.sources.clone() });
            }
        }
        // a login the browser sent by itself and that was found right not long ago
        if let Some((key, _, _)) = basic(req) {
            if let Some(h) = held(&self.basic, &key) {
                match h.who(&web.users) {
                    Some(w) => return Some(w),
                    None => drop(self.basic.lock().remove(&key)),
                }
            }
        }
        None
    }

    /// Looks at a login the browser sent by itself: the password against its bcrypt, in a
    /// thread of its own. Right: it counts for an hour. Wrong ones count as failed logins.
    async fn check_basic(&self, app: &App, ip: IpAddr, (key, name, password): (String, String, String)) -> Option<Who> {
        {
            let mut f = self.failures.lock();
            if let Some((n, since)) = f.get(&ip).copied() {
                if since.elapsed() > Duration::from_secs(600) {
                    f.remove(&ip);
                } else if n >= 10 {
                    return None;
                }
            }
        }
        let user = app.run().config.web.users.iter().find(|u| u.name == name).cloned();
        let ok = match &user {
            Some(u) => {
                let hash = u.password.clone();
                tokio::task::spawn_blocking(move || bcrypt::verify(password, &hash).unwrap_or(false)).await.unwrap_or(false)
            }
            None => false,
        };
        let Some(u) = user.filter(|_| ok) else {
            let mut f = self.failures.lock();
            f.entry(ip).or_insert((0, Instant::now())).0 += 1;
            return None;
        };
        let who = Who { name: u.name.clone(), role: u.role, sources: u.sources.clone() };
        let mut b = self.basic.lock();
        b.retain(|_, (_, until)| Instant::now() < *until);
        b.insert(key, (Held::of(&u), Instant::now() + BASIC_FOR));
        Some(who)
    }
}

/// Every /api request but the login passes here; with `web.basic_auth` every request does.
pub async fn guard(State(app): State<Arc<App>>, mut req: Request<Body>, next: Next) -> Response {
    if foreign(&req) {
        return (StatusCode::FORBIDDEN, "sent by a page of another site: refused").into_response();
    }
    let path = req.uri().path().to_string();
    let (open, ask) = {
        let run = app.run();
        (run.config.web.users.is_empty() && run.config.web.tokens.is_empty(), run.config.web.basic_auth && !run.config.web.users.is_empty())
    };
    let api = path.starts_with("/api/") || path == "/metrics" || path.starts_with("/listen");
    if open || (!ask && (!api || path == "/api/login")) {
        req.extensions_mut().insert(IsAdmin(open));
        req.extensions_mut().insert(LoginName::default());
        return next.run(req).await;
    }
    let mut who = app.auth.who(&app, &req);
    if who.is_none() {
        // taken out of the request before anything is waited for
        let ip = req.extensions().get::<ConnectInfo<std::net::SocketAddr>>().map(|c| network(c.0.ip()));
        if let (Some(ip), Some(sent)) = (ip, basic(&req)) {
            who = app.auth.check_basic(&app, ip, sent).await;
        }
    }
    let Some(who) = who else {
        if ask {
            // the browser asks for name and password itself and sends them with every request
            return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Basic realm=\"DABforge\", charset=\"UTF-8\"")], "login needed").into_response();
        }
        return (StatusCode::UNAUTHORIZED, "login needed").into_response();
    };
    req.extensions_mut().insert(IsAdmin(who.role == Role::Admin));
    req.extensions_mut().insert(LoginName(who.name.clone()));
    if !api {
        // the pages of the web UI: for anyone who is logged in
        return next.run(req).await;
    }
    let write = req.method() != Method::GET;
    let allowed = match who.role {
        Role::Admin => true,
        Role::Viewer => !write,
        Role::Push => write && path.starts_with("/api/nowplaying/") && source_ok(&who, &path),
        Role::Editor => !write || (path.starts_with("/api/nowplaying/") && source_ok(&who, &path)) || path.starts_with("/api/slide/"),
    };
    if !allowed {
        return (StatusCode::FORBIDDEN, "not allowed for this login").into_response();
    }
    next.run(req).await
}

fn source_ok(who: &Who, path: &str) -> bool {
    // /api/nowplaying/<source> and /api/nowplaying/<source>/next
    let src = path.trim_start_matches("/api/nowplaying/").split('/').next().unwrap_or_default();
    who.sources.is_empty() || who.sources.iter().any(|s| s == src)
}

#[derive(serde::Deserialize)]
pub struct Login {
    name: String,
    password: String,
}

pub async fn login(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<std::net::SocketAddr>, Json(l): Json<Login>) -> Response {
    let ip = network(addr.ip());
    {
        let mut f = app.auth.failures.lock();
        if let Some((n, since)) = f.get(&ip).copied() {
            if since.elapsed() > Duration::from_secs(600) {
                f.remove(&ip);
            } else if n >= 10 {
                return (StatusCode::TOO_MANY_REQUESTS, "too many failed logins, wait 10 minutes").into_response();
            }
        }
    }
    let user = app.run().config.web.users.iter().find(|u| u.name == l.name).cloned();
    let ok = match &user {
        // bcrypt in a blocking thread, not on the server's workers
        Some(u) => {
            let (pw, hash) = (l.password.clone(), u.password.clone());
            tokio::task::spawn_blocking(move || bcrypt::verify(pw, &hash).unwrap_or(false)).await.unwrap_or(false)
        }
        None => false,
    };
    let Some(u) = user.filter(|_| ok) else {
        let mut f = app.auth.failures.lock();
        let e = f.entry(ip).or_insert((0, Instant::now()));
        e.0 += 1;
        return (StatusCode::UNAUTHORIZED, "wrong name or password").into_response();
    };
    let token = random_hex(32);
    app.auth.sessions.lock().insert(token.clone(), (Held::of(&u), Instant::now() + SESSION));
    ([(header::SET_COOKIE, format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", SESSION.as_secs()))], Json(serde_json::json!({ "name": u.name, "role": u.role }))).into_response()
}

pub async fn logout(State(app): State<Arc<App>>, req: Request<Body>) -> Response {
    if let Some(t) = cookie(&req) {
        app.auth.sessions.lock().remove(&t);
    }
    ([(header::SET_COOKIE, format!("{COOKIE}=; Path=/; HttpOnly; Max-Age=0"))], "bye").into_response()
}

pub async fn me(State(app): State<Arc<App>>, req: Request<Body>) -> Response {
    if app.run().config.web.users.is_empty() {
        return Json(serde_json::json!({ "name": "", "role": "admin", "open": true })).into_response();
    }
    match app.auth.who(&app, &req) {
        Some(w) => Json(serde_json::json!({ "name": w.name, "role": w.role })).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dabforge_config::User;

    fn request(method: &str, headers: &[(&str, &str)]) -> Request<Body> {
        let mut b = Request::builder().method(method).uri("/api/apply");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        b.body(Body::empty()).unwrap()
    }

    #[test]
    fn a_page_of_another_site_cannot_change_anything() {
        let here = ("host", "panel.example:9090");
        // the panel's own pages, scripts and playouts
        assert!(!foreign(&request("POST", &[here, ("origin", "http://panel.example:9090")])));
        assert!(!foreign(&request("POST", &[here, ("origin", "http://PANEL.example:9090"), ("sec-fetch-site", "same-origin")])));
        assert!(!foreign(&request("POST", &[here])));
        assert!(!foreign(&request("PUT", &[("host", "127.0.0.1:9090"), ("origin", "https://panel.example"), ("x-forwarded-host", "panel.example")])));
        // reading is not held back: a page of another site cannot read the answer anyway
        assert!(!foreign(&request("GET", &[here, ("origin", "https://elsewhere.example")])));
        // another site, another port of this host, a page without a site of its own
        for origin in ["https://elsewhere.example", "http://panel.example:8080", "http://panel.example", "null"] {
            for method in ["POST", "PUT", "DELETE", "PATCH"] {
                assert!(foreign(&request(method, &[here, ("origin", origin)])), "{method} from {origin}");
            }
            assert!(foreign(&request("GET", &[here, ("origin", origin), ("upgrade", "websocket")])), "a socket from {origin}");
        }
        assert!(foreign(&request("POST", &[here, ("sec-fetch-site", "cross-site")])));
        assert!(foreign(&request("POST", &[("host", "127.0.0.1:9090"), ("origin", "https://elsewhere.example"), ("x-forwarded-host", "panel.example")])));
    }

    #[test]
    fn a_login_counts_as_long_as_the_config_agrees() {
        let user = |name: &str, hash: &str, role| User { name: name.into(), password: hash.into(), role, sources: vec![] };
        let held = Held::of(&user("ann", "$2b$hash-one", Role::Admin));
        let role = |users: &[User]| held.who(users).map(|w| w.role);
        assert_eq!(role(&[user("ann", "$2b$hash-one", Role::Admin)]), Some(Role::Admin));
        assert_eq!(role(&[user("ann", "$2b$hash-one", Role::Viewer)]), Some(Role::Viewer), "a lowered role counts at once");
        assert_eq!(role(&[user("ann", "$2b$hash-two", Role::Admin)]), None, "another password ends it");
        assert_eq!(role(&[user("bob", "$2b$hash-one", Role::Admin)]), None, "a user taken out ends it");
        assert_eq!(role(&[]), None);
    }
}
