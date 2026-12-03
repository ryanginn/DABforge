//! Live view of a multiplex: its EDI output over TCP, decoded by the MagicDAB receiver core
//! (ensemble, labels, DLS / DL Plus, slides, audio levels, AU errors).

mod diff;
mod live;

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{RecvTimeoutError, Sender};
use magicdab_dab::ensemble::{Ensemble, Label};
use magicdab_dab::eti::StreamParser;
use magicdab_dab::receiver::{EtiFrame, ReceiverHandle, RxCommand, RxEvent, ServiceKey};
use parking_lot::{Mutex, RwLock};

pub use diff::diff;
pub use live::{LiveMux, LiveService, LiveSubchannel, ServiceState, SlideInfo};

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone)]
pub struct Slide {
    pub mime: String,
    pub data: Arc<Vec<u8>>,
}

/// State shared with the web server.
#[derive(Default)]
pub struct Shared {
    pub live: RwLock<LiveMux>,
    /// Last slide per SId.
    pub slides: RwLock<HashMap<u32, Slide>>,
}

pub struct Options {
    pub id: String,
    /// "host:port" of an EDI over TCP server
    pub edi: String,
    pub decode_audio: bool,
    /// Below this level (dBFS, one-second RMS) a service counts as silent.
    pub silence_db: f32,
}

/// A running monitor; its threads stop when it is dropped.
pub struct Monitor {
    pub id: String,
    pub shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Monitor {
    pub fn start(opts: Options) -> std::io::Result<Monitor> {
        let shared = Arc::new(Shared::default());
        {
            let mut l = shared.live.write();
            l.id = opts.id.clone();
            l.edi = opts.edi.clone();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let handle = receiver();
        // where the frames go: the receiver of now, another one when it had to start anew
        let eti = Arc::new(Mutex::new(handle.eti.clone()));

        let (sh, st, edi, to) = (shared.clone(), stop.clone(), opts.edi.clone(), eti.clone());
        std::thread::Builder::new().name(format!("edi-{}", opts.id)).spawn(move || net_loop(&edi, &to, &sh, &st))?;
        let (sh, st) = (shared.clone(), stop.clone());
        let (decode_audio, silence_db) = (opts.decode_audio, opts.silence_db);
        std::thread::Builder::new().name(format!("mon-{}", opts.id)).spawn(move || Events::new(sh, decode_audio, silence_db).run(handle, &eti, &st))?;
        Ok(Monitor { id: opts.id, shared, stop })
    }
}

/// A receiver core for ETI frames, with the texts and slides of every station and the data services.
fn receiver() -> ReceiverHandle {
    let handle = ReceiverHandle::start();
    handle.set_eti_mode(true);
    // taken when the queue starts anew: a receiver that got going before the line above waits
    // for samples
    handle.queue.reset();
    handle.send(RxCommand::BackgroundPad(true));
    handle.send(RxCommand::DataServices(true));
    handle
}

/// Seconds the receiver may leave every frame that comes in untaken before it is started anew.
const STUCK_S: u32 = 15;

fn connect(addr: &str) -> std::io::Result<TcpStream> {
    let sa = addr.to_socket_addrs()?.next().ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, "address not found"))?;
    let s = TcpStream::connect_timeout(&sa, Duration::from_secs(5))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s)
}

fn set_error(shared: &Shared, e: impl ToString) {
    let mut l = shared.live.write();
    l.connected = false;
    l.last_error = Some(e.to_string());
}

/// Reads EDI from the server, hands ETI frames to the receiver; reconnects with a growing pause
/// (one connection at a time, never a burst).
fn net_loop(edi: &str, eti: &Mutex<Sender<EtiFrame>>, shared: &Shared, stop: &AtomicBool) {
    let mut pause = 5u64;
    while !stop.load(Ordering::Relaxed) {
        match connect(edi) {
            Ok(mut s) => {
                {
                    let mut l = shared.live.write();
                    l.connected = true;
                    l.connected_since = Some(unix_now());
                    l.last_error = None;
                }
                pause = 5;
                let mut parser = StreamParser::new(true);
                let mut buf = vec![0u8; 64 * 1024];
                while !stop.load(Ordering::Relaxed) {
                    match s.read(&mut buf) {
                        Ok(0) => {
                            set_error(shared, "closed by the server");
                            break;
                        }
                        Ok(n) => {
                            let (mut frames, mut dropped) = (0u64, 0u64);
                            let to = eti.lock().clone();
                            parser.push(&buf[..n], |f| {
                                frames += 1;
                                if to.try_send(f).is_err() {
                                    dropped += 1;
                                }
                            });
                            let mut l = shared.live.write();
                            l.bytes += n as u64;
                            l.frames += frames;
                            l.dropped_frames += dropped;
                            if frames > 0 {
                                l.last_frame = Some(unix_now());
                            }
                        }
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                            set_error(shared, "no data for 10 s");
                            break;
                        }
                        Err(e) => {
                            set_error(shared, e);
                            break;
                        }
                    }
                }
            }
            Err(e) => set_error(shared, e),
        }
        for _ in 0..pause {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        pause = (pause * 2).min(60);
    }
}

#[derive(Default)]
struct Level {
    sum_sq: f64,
    n: u64,
    peak: f32,
}

struct Events {
    shared: Arc<Shared>,
    decode_audio: bool,
    silence_db: f32,
    started: HashSet<u32>,
    levels: HashMap<u32, Level>,
    /// AU errors per SId at the previous ticks (last 10 s)
    error_history: HashMap<u32, Vec<u64>>,
}

fn label_text(label: &Option<Label>) -> (String, String) {
    label.as_ref().map(|l| (l.text.trim().to_string(), l.short.trim().to_string())).unwrap_or_default()
}

fn db(v: f64) -> f32 {
    (20.0 * v.max(1e-9).log10()) as f32
}

impl Events {
    fn new(shared: Arc<Shared>, decode_audio: bool, silence_db: f32) -> Self {
        Self { shared, decode_audio, silence_db, started: HashSet::new(), levels: HashMap::new(), error_history: HashMap::new() }
    }

    fn run(mut self, mut handle: ReceiverHandle, eti: &Mutex<Sender<EtiFrame>>, stop: &AtomicBool) {
        let mut tick = Instant::now();
        // frames that came and frames left untaken at the last second, and for how long every one was
        let (mut seen, mut stuck_s) = ((0u64, 0u64), 0u32);
        while !stop.load(Ordering::Relaxed) {
            match handle.events.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => self.event(ev, &handle),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if tick.elapsed() >= Duration::from_secs(1) {
                tick = Instant::now();
                self.second();
                let now = {
                    let l = self.shared.live.read();
                    (l.frames, l.dropped_frames)
                };
                let came = now.0.saturating_sub(seen.0);
                stuck_s = if came > 0 && now.1.saturating_sub(seen.1) >= came { stuck_s + 1 } else { 0 };
                seen = now;
                if stuck_s >= STUCK_S {
                    // the receiver takes no frame any more (it hangs): another one in its place. The
                    // one that hangs cannot be stopped or waited for, it is left as it is
                    eprintln!("monitor {}: the receiver took no frame for {STUCK_S} s, it starts anew", self.shared.live.read().id);
                    std::mem::forget(std::mem::replace(&mut handle, receiver()));
                    *eti.lock() = handle.eti.clone();
                    self.started.clear();
                    self.levels.clear();
                    self.error_history.clear();
                    self.shared.live.write().receiver_restarts += 1;
                    stuck_s = 0;
                }
            }
        }
    }

    fn event(&mut self, ev: RxEvent, handle: &ReceiverHandle) {
        match ev {
            RxEvent::Ensemble(ens, _) => self.ensemble(&ens, handle),
            RxEvent::Signal(si) => {
                let mut l = self.shared.live.write();
                l.synced = si.synced;
                l.fib_error_rate = si.fib_error_rate;
            }
            RxEvent::Label { key, label } => {
                let mut l = self.shared.live.write();
                if let Some(s) = l.service_mut(key.sid) {
                    s.dls = Some(label.text.clone());
                    s.dl_plus = label.tags.iter().map(|t| (t.name.to_string(), t.text.clone())).collect();
                    s.item_running = label.item_running;
                    s.item_toggle = label.item_toggle;
                    s.dls_at = Some(unix_now());
                }
            }
            RxEvent::XpadObject { key, object, .. } => {
                let mime = object.mime.clone().filter(|m| m.starts_with("image/")).or_else(|| sniff_image(&object.body).map(str::to_string));
                let Some(mime) = mime else { return };
                let info = SlideInfo { name: object.content_name.clone(), mime: mime.clone(), bytes: object.body.len(), at: unix_now() };
                self.shared.slides.write().insert(key.sid, Slide { mime, data: Arc::new(object.body) });
                let mut l = self.shared.live.write();
                if let Some(s) = l.service_mut(key.sid) {
                    s.slides += 1;
                    s.slide = Some(info);
                }
            }
            RxEvent::Stats { key, stats, .. } => {
                let mut l = self.shared.live.write();
                if let Some(s) = l.service_mut(key.sid) {
                    s.au_ok = stats.au_ok;
                    s.au_errors = stats.au_errors;
                    s.rs_uncorrectable = stats.rs_uncorrectable;
                    s.superframes = stats.superframes;
                    s.stats_at = Some(unix_now());
                }
            }
            RxEvent::AudioFormat { key, format, .. } => {
                let mut l = self.shared.live.write();
                if let Some(s) = l.service_mut(key.sid) {
                    let mut f = format!("{} {} kHz", format.codec, format.sample_rate / 1000);
                    if format.ps {
                        f.push_str(" PS");
                    } else if format.sbr {
                        f.push_str(" SBR");
                    }
                    f.push_str(if format.stereo { " stereo" } else { " mono" });
                    s.audio_format = Some(f);
                }
            }
            RxEvent::Audio { key, pcm } => {
                let lv = self.levels.entry(key.sid).or_default();
                for &x in &pcm {
                    lv.sum_sq += f64::from(x) * f64::from(x);
                    lv.peak = lv.peak.max(x.abs());
                }
                lv.n += pcm.len() as u64;
            }
            RxEvent::ServiceStopped { key } => {
                self.started.remove(&key.sid);
            }
            RxEvent::DataObject { sid, .. } => {
                let mut l = self.shared.live.write();
                if let Some(s) = l.service_mut(sid) {
                    s.data_objects += 1;
                }
            }
            _ => {}
        }
    }

    fn ensemble(&mut self, ens: &Ensemble, handle: &ReceiverHandle) {
        let mut l = self.shared.live.write();
        l.eid = ens.eid;
        l.ecc = ens.ecc;
        let (label, short) = label_text(&ens.label);
        l.label = label;
        l.short_label = short;
        l.subchannels = ens
            .subchannels
            .values()
            .map(|sc| {
                let users: Vec<_> = ens.services.values().filter(|s| s.components.iter().any(|c| c.subch_id == Some(sc.id))).collect();
                LiveSubchannel {
                    id: sc.id,
                    start: sc.start,
                    size: sc.size,
                    bitrate: sc.bitrate,
                    protection: sc.protection_label.clone(),
                    audio: users.iter().any(|s| s.components.iter().any(|c| c.subch_id == Some(sc.id) && c.is_audio())),
                    services: users.iter().map(|s| label_text(&s.label).0).collect(),
                }
            })
            .collect();
        l.used_cu = l.subchannels.iter().map(|s| u32::from(s.size)).sum();

        let mut services = Vec::new();
        for s in ens.services.values() {
            let primary = s.primary();
            let subch = primary.and_then(|c| c.subch_id);
            let (label, short) = label_text(&s.label);
            let kind = match primary {
                Some(c) if c.is_dabplus() => "DAB+",
                Some(c) if c.is_audio() => "DAB",
                _ => "data",
            };
            let mut svc = l.services.iter().find(|x| x.sid == s.sid).cloned().unwrap_or_default();
            svc.sid = s.sid;
            svc.label = label;
            svc.short_label = short;
            svc.pty = s.pty;
            svc.kind = kind.to_string();
            svc.subch = subch;
            if let Some(sc) = subch.and_then(|id| ens.subchannels.get(&id)) {
                svc.bitrate = sc.bitrate;
                svc.protection = sc.protection_label.clone();
            }
            if self.decode_audio && kind != "data" && self.started.insert(s.sid) {
                handle.send(RxCommand::StartService(ServiceKey { sid: s.sid, scids: 0 }));
            }
            services.push(svc);
        }
        l.services = services;
    }

    /// Once a second: audio levels, silence counters and the state of every service.
    fn second(&mut self) {
        let now = unix_now();
        let mut l = self.shared.live.write();
        let mux_ok = l.connected && l.last_frame.is_some_and(|t| now.saturating_sub(t) < 5);
        for s in &mut l.services {
            match self.levels.get_mut(&s.sid) {
                Some(lv) if lv.n > 0 => {
                    let level = db((lv.sum_sq / lv.n as f64).sqrt());
                    s.level_db = Some(level);
                    s.peak_db = Some(db(f64::from(lv.peak)));
                    s.silent_s = if level < self.silence_db { s.silent_s + 1 } else { 0 };
                    s.audio_at = Some(now);
                    *lv = Level::default();
                }
                _ => {
                    if s.audio_at.is_some_and(|t| now.saturating_sub(t) > 3) {
                        s.level_db = None;
                        s.peak_db = None;
                    }
                }
            }
            let hist = self.error_history.entry(s.sid).or_default();
            hist.push(s.au_errors);
            if hist.len() > 10 {
                hist.remove(0);
            }
            let recent_errors = s.au_errors.saturating_sub(hist[0]);
            s.state = if !mux_ok {
                ServiceState::NoData
            } else if s.kind == "data" {
                ServiceState::Ok
            } else if !self.decode_audio {
                if s.stats_at.is_some() && recent_errors > 0 {
                    ServiceState::Unstable
                } else {
                    ServiceState::Ok
                }
            } else if s.audio_at.is_none() {
                ServiceState::Starting
            } else if s.level_db.is_none() {
                ServiceState::NoData
            } else if recent_errors > 0 {
                ServiceState::Unstable
            } else if s.silent_s >= 10 {
                ServiceState::Silence
            } else {
                ServiceState::Ok
            };
        }
    }
}

/// Image type from the first bytes (never trust the sender's type).
fn sniff_image(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else {
        None
    }
}
