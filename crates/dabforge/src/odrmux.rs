//! A mux made by ODR-DabMux. DABforge writes its config from the mux, starts the program and keeps
//! it running, and hands it what it makes itself: the audio of its encoders and of the stations
//! taken from partners (EDI, one frame a packet, as odr-audioenc `-e` sends it) and the data of the
//! programme guide and Journaline (files it reads whole and plays in a loop). Inputs from outside
//! (odr-audioenc over ZeroMQ or EDI, files) go to ODR-DabMux straight. Over its remote control
//! DABforge tells it what changes while it runs: stations taken off the list and put back,
//! announcements, a changed config (taken over without a restart where ODR-DabMux can do that).
//! Its statistics come back into the view of the mux.

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dabforge_config::{Input, Mux, Subchannel};
use dabforge_odr::export::{self, Feed};
use parking_lot::Mutex;

use super::{awaited_of, keep, make_input, service_subch, MuxRt, MuxStats, SubRt, SubView};
use crate::runtime::{Later, Wiring};

/// The ODR-DabMux program: $DABFORGE_ODR_DABMUX, else odr-dabmux beside DABforge's own program or
/// in /usr/local/bin or /usr/bin.
pub(super) fn program() -> Option<String> {
    // looked for once: a program that is there but does not start (a library missing) does not count
    static FOUND: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let named = std::env::var("DABFORGE_ODR_DABMUX").ok().filter(|p| !p.trim().is_empty()).map(PathBuf::from);
            let own = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("odr-dabmux")));
            let path = named.into_iter().chain(own).chain(["/usr/local/bin/odr-dabmux", "/usr/bin/odr-dabmux"].map(PathBuf::from)).find(|p| p.is_file())?;
            match Command::new(&path).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).output() {
                Ok(o) if o.status.success() => Some(path.to_string_lossy().into_owned()),
                Ok(o) => {
                    eprintln!("ODR-DabMux {}: does not start ({}): {}; DABforge's own multiplexer runs the muxes", path.display(), o.status, String::from_utf8_lossy(&o.stderr).trim());
                    None
                }
                Err(e) => {
                    eprintln!("ODR-DabMux {}: {e}; DABforge's own multiplexer runs the muxes", path.display());
                    None
                }
            }
        })
        .clone()
}

/// The program that makes `m`, when ODR-DabMux does: `engine = "odr"`, or no engine named and the
/// program is there. None: DABforge's own multiplexer.
pub(super) fn wanted(m: &Mux) -> Option<String> {
    match m.engine.as_deref() {
        Some("builtin") => None,
        Some("odr") => Some(program().unwrap_or_else(|| "odr-dabmux".into())),
        _ => program(),
    }
}

/// How long a port given out stays reserved: the program binds it within seconds.
const PORT_HELD: Duration = Duration::from_secs(600);

/// A port on 127.0.0.1 that nothing listens on and that was not given out in the last ten minutes.
/// The kernel hands out a port that was free a moment ago again: two muxes then got the same input
/// port, the second ODR-DabMux could not bind it and started again every three seconds without end.
fn free_port() -> u16 {
    static GIVEN: std::sync::OnceLock<Mutex<HashMap<u16, Instant>>> = std::sync::OnceLock::new();
    let given = GIVEN.get_or_init(Default::default);
    for _ in 0..64 {
        let Some(port) = std::net::TcpListener::bind("127.0.0.1:0").ok().and_then(|l| l.local_addr().ok()).map(|a| a.port()) else { continue };
        let mut g = given.lock();
        let now = Instant::now();
        g.retain(|_, at| now.duration_since(*at) < PORT_HELD);
        if let std::collections::hash_map::Entry::Vacant(e) = g.entry(port) {
            e.insert(now);
            return port;
        }
    }
    0
}

/// "tcp://*:9001" for an address the config may write as "tcp://*:9001", "0.0.0.0:9001" or "9001".
fn listen_uri(uri: &str) -> String {
    if uri.contains("://") {
        return uri.replace("0.0.0.0", "*");
    }
    match dabforge_config::port_of(uri).or_else(|| uri.trim().parse().ok()) {
        Some(p) => format!("tcp://*:{p}"),
        None => uri.to_string(),
    }
}

/// One mux run by ODR-DabMux.
pub(super) struct OdrRt {
    id: String,
    program: String,
    dir: PathBuf,
    conf: PathBuf,
    /// the remote control (ZeroMQ request / reply)
    remote: String,
    /// the statistics (ZeroMQ request / reply)
    management: String,
    /// how each sub-channel reaches it
    feeds: Mutex<HashMap<String, Feed>>,
    /// the config it runs
    cfg: Mutex<Mux>,
    child: Mutex<Option<Child>>,
    started: Mutex<Option<Instant>>,
    done: AtomicBool,
    /// the SIds written off the list into the config last written (switched off, or hidden then)
    written_off: Mutex<BTreeSet<u32>>,
    /// counts the configs written: what the remote control was told before is gone with each
    written: std::sync::atomic::AtomicU64,
    /// the input queues of the sub-channels now, by id (those of inputs from outside hold what the
    /// statistics say of them)
    queues: Mutex<Vec<(String, dabforge_mux::input::SharedQueue)>>,
}

impl OdrRt {
    /// The program goes off for good.
    pub(super) fn end(&self) {
        self.done.store(true, Ordering::Relaxed);
        self.kill();
    }

    fn kill(&self) {
        if let Some(mut c) = self.child.lock().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        *self.started.lock() = None;
    }

    /// Whether the program runs; one that ended is said so and taken away.
    fn running(&self) -> bool {
        let mut g = self.child.lock();
        let Some(c) = g.as_mut() else { return false };
        match c.try_wait() {
            Ok(None) => true,
            Ok(Some(st)) => {
                crate::events::log("mux", format!("{}: ODR-DabMux ended ({st})", self.id));
                *g = None;
                false
            }
            Err(_) => false,
        }
    }

    fn launch(&self) -> std::io::Result<()> {
        let mut child = Command::new(&self.program).arg(&self.conf).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        // what it says goes into DABforge's log, a line at a time
        for (pipe, name) in [(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), "out"), (child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), "err")] {
            let Some(pipe) = pipe else { continue };
            let id = self.id.clone();
            let _ = std::thread::Builder::new().name(format!("odr-{name} {id}")).spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    eprintln!("odr {id}: {line}");
                }
            });
        }
        *self.child.lock() = Some(child);
        *self.started.lock() = Some(Instant::now());
        Ok(())
    }

    /// Writes the config of `m` with `feeds`, the stations of `off` off the list (to a new file put
    /// in place at once: the program never reads half of one).
    fn write(&self, m: &Mux, feeds: &HashMap<String, Feed>, off: &BTreeSet<u32>) -> Result<(), String> {
        // the config as it is set, without the stations that are off the list for a while
        let reconfig_counter = Some(fig07::count(&self.id, &fig07::key(m)));
        let mut m = m.clone();
        for s in &mut m.services {
            s.enabled = s.enabled && !off.contains(&s.sid.0);
        }
        let text = export::mux_conf(&m, &export::Run { feeds, management_port: dabforge_config::port_of(&self.management).unwrap_or(0), remote: self.remote.clone(), reconfig_counter })?;
        let tmp = self.conf.with_extension("conf.new");
        std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.conf)).map_err(|e| format!("{}: {e}", self.conf.display()))?;
        *self.written_off.lock() = m.services.iter().filter(|s| !s.enabled).map(|s| s.sid.0).collect();
        self.written.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// The Count of FIG 0/7 (EN 300 401 clause 6.4.2), one more for every change of a mux. A receiver
/// that finds the count it stored for an ensemble takes the rest of what it stored as valid: a config
/// that differs gets the next count also when it comes with a restart of ODR-DabMux, the same config
/// keeps its count when DABforge starts again. ODR-DabMux takes the count of the file at its start
/// and adds one at every reconfiguration, as DABforge does here for every config it writes.
pub mod fig07 {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use parking_lot::Mutex;

    /// Beside the config: one line per mux, "id count key". Set by `dabforge run`; without it the
    /// counts start at 0 with every start.
    static FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    static NOW: Mutex<Option<HashMap<String, (u16, String)>>> = Mutex::new(None);

    pub fn keep_in(dir: &Path) {
        let _ = FILE.set(dir.join("dabforge.fig07"));
    }

    /// What tells one config from another: all of the mux as it is configured.
    pub fn key(m: &dabforge_config::Mux) -> String {
        crate::auth::sha256_hex(&serde_json::to_string(m).unwrap_or_default())
    }

    fn read(text: &str) -> HashMap<String, (u16, String)> {
        text.lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                let (id, n, k) = (f.next()?, f.next()?.parse::<u16>().ok()?, f.next()?);
                Some((id.to_string(), (n % 1024, k.to_string())))
            })
            .collect()
    }

    /// The count for this config of the mux: the one it had, or the next one when it changed.
    pub(super) fn next(counts: &mut HashMap<String, (u16, String)>, mux: &str, key: &str) -> u16 {
        let n = match counts.get(mux) {
            Some((n, k)) if k == key => *n,
            Some((n, _)) => (n + 1) % 1024,
            None => 0,
        };
        counts.insert(mux.to_string(), (n, key.to_string()));
        n
    }

    pub fn count(mux: &str, key: &str) -> u16 {
        let mut now = NOW.lock();
        let counts = now.get_or_insert_with(|| FILE.get().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| read(&t)).unwrap_or_default());
        let n = next(counts, mux, key);
        if let Some(f) = FILE.get() {
            let mut lines: Vec<String> = counts.iter().map(|(id, (n, k))| format!("{id} {n} {k}")).collect();
            lines.sort();
            let tmp = f.with_extension("fig07.new");
            if let Err(e) = std::fs::write(&tmp, lines.join("\n") + "\n").and_then(|()| std::fs::rename(&tmp, f)) {
                eprintln!("{}: {e}", f.display());
            }
        }
        n
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_count_moves_on_with_a_change_and_stays_with_the_same_config() {
            let mut c = read("other 5 aa\nbroken line\n");
            assert_eq!(next(&mut c, "main", "k1"), 0, "a mux not seen before starts at 0");
            assert_eq!(next(&mut c, "main", "k1"), 0, "the same config: the same count");
            assert_eq!(next(&mut c, "main", "k2"), 1);
            assert_eq!(next(&mut c, "main", "k1"), 2, "back to an earlier config is a change too");
            assert_eq!(next(&mut c, "other", "aa"), 5, "the count of the file");
            c.insert("wrap".into(), (1023, "x".into()));
            assert_eq!(next(&mut c, "wrap", "y"), 0, "modulo 1024");
        }
    }
}

/// A ZeroMQ request / reply client of the remote control or the statistics; a socket that did not
/// get its answer is dropped (a request socket waits for ever otherwise) and made anew.
struct Ask {
    rt: tokio::runtime::Runtime,
    at: String,
    sock: Option<zeromq::ReqSocket>,
}

impl Ask {
    fn new(at: &str) -> std::io::Result<Self> {
        Ok(Self { rt: tokio::runtime::Builder::new_current_thread().enable_all().build()?, at: at.to_string(), sock: None })
    }

    fn ask(&mut self, parts: &[&str]) -> Result<Vec<String>, String> {
        use zeromq::{Socket, SocketRecv, SocketSend};
        let at = self.at.clone();
        let sock = self.sock.take();
        let wait = Duration::from_millis(1500);
        let mut msg = zeromq::ZmqMessage::from(parts[0].to_string());
        for p in &parts[1..] {
            msg.push_back(bytes::Bytes::from(p.to_string()));
        }
        let r: Result<(zeromq::ReqSocket, Vec<String>), String> = self.rt.block_on(async move {
            let mut s = match sock {
                Some(s) => s,
                None => {
                    let mut s = zeromq::ReqSocket::new();
                    match tokio::time::timeout(wait, s.connect(&at)).await {
                        Ok(Ok(())) => s,
                        Ok(Err(e)) => return Err(e.to_string()),
                        Err(_) => return Err("no answer".into()),
                    }
                }
            };
            match tokio::time::timeout(wait, s.send(msg)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e.to_string()),
                Err(_) => return Err("no answer".into()),
            }
            match tokio::time::timeout(wait, s.recv()).await {
                Ok(Ok(m)) => Ok((s, m.into_vec().iter().map(|b| String::from_utf8_lossy(b).into_owned()).collect())),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("no answer".into()),
            }
        });
        let (s, reply) = r?;
        self.sock = Some(s);
        Ok(reply)
    }

    /// `set <module> <parameter> <value>`: an error when the answer is not "ok".
    fn set(&mut self, module: &str, parameter: &str, value: &str) -> Result<(), String> {
        let reply = self.ask(&["set", module, parameter, value])?;
        match reply.first().map(String::as_str) {
            Some("ok") => Ok(()),
            _ => Err(reply.join(": ")),
        }
    }
}

/// How a sub-channel reaches ODR-DabMux, and what DABforge runs for it.
fn feed_sub(mux: &str, s: &Subchannel, dir: &Path, w: &mut Wiring) -> (Feed, SubRt) {
    let stop = Arc::new(AtomicBool::new(false));
    // a queue that only holds what the statistics say of an input from outside, for the watcher
    let watched = |stop: Arc<AtomicBool>| SubRt { cfg: s.clone(), queue: Some(dabforge_mux::input::queue(1, 1)), stop, packets: None };
    match &s.input {
        Input::Zmq { uri, buffer, prebuffer } => (Feed::Zmq { uri: listen_uri(uri), buffer: buffer.unwrap_or(42), prebuffer: prebuffer.unwrap_or(21) }, watched(stop)),
        Input::Encoder { external_zmq: Some(uri), .. } => (Feed::Zmq { uri: listen_uri(uri), buffer: 42, prebuffer: 21 }, watched(stop)),
        Input::Edi { uri } => (Feed::Edi { uri: listen_uri(uri), buffer: 125, prebuffer: 42 }, watched(stop)),
        Input::File { path, .. } => (Feed::File { path: path.clone() }, SubRt { cfg: s.clone(), queue: None, stop, packets: None }),
        Input::Spi { .. } | Input::Journaline { .. } => {
            let (_, rt) = make_input(mux, s, w);
            let path = dir.join(format!("{}.dat", clean(&s.id)));
            spawn_packet_file(rt.packets.clone().unwrap_or_default(), path.clone(), rt.stop.clone());
            (Feed::File { path: path.to_string_lossy().into_owned() }, rt)
        }
        Input::Encoder { external_zmq: None, .. } | Input::Take { .. } => {
            let (_, rt) = make_input(mux, s, w);
            let port = free_port();
            if let Some(q) = rt.queue.clone() {
                spawn_edi_feed(format!("{mux}/{}", s.id), q, s.bitrate as usize * 3, port, rt.stop.clone());
            }
            // the frames come in lumps of five (a superframe) or as a partner sends them
            (Feed::Edi { uri: format!("tcp://127.0.0.1:{port}"), buffer: 100, prebuffer: 25 }, rt)
        }
    }
}

fn clean(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// The frames of a queue, as they come, as EDI to the input of ODR-DabMux on `port` (connected
/// again whenever it is away, as when the program starts anew).
fn spawn_edi_feed(name: String, q: dabforge_mux::input::SharedQueue, frame_len: usize, port: u16, stop: Arc<AtomicBool>) {
    let feed = dabforge_exchange::Feed::default();
    let state: dabforge_exchange::SharedState = Arc::default();
    if let Err(e) = dabforge_exchange::give::edi_connect(&format!("127.0.0.1:{port}"), &feed, state, stop.clone()) {
        eprintln!("{name}: EDI to ODR-DabMux: {e}");
        return;
    }
    let _ = std::thread::Builder::new().name(format!("feed {name}")).spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let (frames, levels) = {
                let mut g = q.lock();
                (g.take_all(), g.level)
            };
            for f in frames.iter().filter(|f| f.len() == frame_len) {
                feed.push(f, frame_len, levels);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    });
}

/// The packets of the data DABforge makes, written to `path` whenever they change: ODR-DabMux
/// reads the file again at every round. Until there are any, one padding packet.
fn spawn_packet_file(buf: Arc<Mutex<Vec<u8>>>, path: PathBuf, stop: Arc<AtomicBool>) {
    fn put(path: &Path, data: &[u8]) {
        let tmp = path.with_extension("dat.new");
        if let Err(e) = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path)) {
            eprintln!("{}: {e}", path.display());
        }
    }
    put(&path, &dabforge_mux::packet::PADDING);
    let write = move |data: &[u8]| put(&path, data);
    let _ = std::thread::Builder::new().name("packets to file".into()).spawn(move || {
        let mut last = None;
        while !stop.load(Ordering::Relaxed) {
            let (sum, data) = {
                let g = buf.lock();
                let mut h = std::collections::hash_map::DefaultHasher::new();
                g.hash(&mut h);
                (h.finish(), if g.is_empty() { None } else { Some(g.clone()) })
            };
            if let Some(d) = data.filter(|_| last != Some(sum)) {
                write(&d);
                last = Some(sum);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Starts ODR-DabMux for `m`.
pub(super) fn start(m: &Mux, program: &str, w: &mut Wiring) -> anyhow::Result<MuxRt> {
    let dir = std::env::temp_dir().join(format!("dabforge-odr-{}", clean(&m.id)));
    std::fs::create_dir_all(&dir)?;
    let mut feeds = HashMap::new();
    let mut subs = Vec::new();
    for s in &m.subchannels {
        let (feed, rt) = feed_sub(&m.id, s, &dir, w);
        feeds.insert(s.id.clone(), feed);
        subs.push(rt);
    }
    let odr = Arc::new(OdrRt {
        id: m.id.clone(),
        program: program.to_string(),
        conf: dir.join("mux.conf"),
        dir,
        remote: format!("tcp://127.0.0.1:{}", free_port()),
        management: format!("tcp://127.0.0.1:{}", free_port()),
        feeds: Mutex::new(HashMap::new()),
        cfg: Mutex::new(m.clone()),
        child: Mutex::new(None),
        started: Mutex::new(None),
        done: AtomicBool::new(false),
        written_off: Mutex::default(),
        written: Default::default(),
        queues: Mutex::default(),
    });
    let awaited = awaited_of(m.services.iter());
    odr.write(m, &feeds, &awaited).map_err(anyhow::Error::msg)?;
    *odr.feeds.lock() = feeds;
    let stats = Arc::new(Mutex::new(MuxStats { id: m.id.clone(), engine: "odr", ..Default::default() }));
    let queues: Vec<(String, dabforge_mux::input::SharedQueue)> = subs.iter().filter_map(|s: &SubRt| Some((s.cfg.id.clone(), s.queue.clone()?))).collect();
    *odr.queues.lock() = queues.clone();
    let (orders, _) = std::sync::mpsc::channel();
    let rt = MuxRt {
        id: m.id.clone(),
        stats,
        announcements: Arc::default(),
        service_subch: service_subch(m),
        muted: Arc::new(AtomicBool::new(false)),
        alarm: m.alarm,
        hidden: Arc::new(Mutex::new(awaited.clone())),
        manual_off: Arc::new(Mutex::new(m.services.iter().filter(|s| !s.enabled).map(|s| s.sid.0).collect())),
        awaited: Arc::new(Mutex::new(awaited)),
        silent_since: Arc::default(),
        guard_sound: Arc::default(),
        queues: queues.clone(),
        cfg: m.clone(),
        subs,
        outs: Arc::default(),
        orders,
        change_s: Arc::default(),
        stop: Arc::new(AtomicBool::new(false)),
        odr: Some(odr.clone()),
    };
    if let Err(e) = odr.launch() {
        w.problem(format!("mux {}: ODR-DabMux ({program}): {e}", m.id));
    }
    spawn_control(odr, rt.clone());
    eprintln!("mux {}: made by ODR-DabMux ({program}), {} sub-channels", m.id, m.subchannels.len());
    Ok(rt)
}

/// What the remote control was told, so that only changes go to it.
#[derive(Default)]
struct Told {
    /// SIds off the service list
    off: BTreeSet<u32>,
    /// announcement entries switched on
    on: BTreeSet<String>,
}

/// Four times a second: the program runs (started again when it ended, stopped while the silence
/// guard holds the output), the stations off the list and the announcements are as DABforge says.
/// Once a second its statistics.
fn spawn_control(odr: Arc<OdrRt>, rt: MuxRt) {
    let _ = std::thread::Builder::new().name(format!("odr {}", odr.id)).spawn(move || {
        let (Ok(mut remote), Ok(mut management)) = (Ask::new(&odr.remote), Ask::new(&odr.management)) else { return };
        // what the program was told since it last started, or since the config it read was written
        let mut told: Option<Told> = None;
        let mut written = odr.written.load(Ordering::Relaxed);
        let mut tick = 0u64;
        let mut last_launch = Instant::now();
        while !odr.done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
            tick += 1;
            if rt.muted.load(Ordering::Relaxed) {
                if odr.running() {
                    odr.kill();
                    crate::events::log("guard", format!("{}: ODR-DabMux stopped while the output is held", odr.id));
                }
                told = None;
                continue;
            }
            if !odr.running() {
                told = None;
                if last_launch.elapsed() >= Duration::from_secs(2) && !odr.done.load(Ordering::Relaxed) {
                    last_launch = Instant::now();
                    match odr.launch() {
                        Ok(()) => crate::events::log("mux", format!("{}: ODR-DabMux started", odr.id)),
                        Err(e) => eprintln!("mux {}: ODR-DabMux: {e}", odr.id),
                    }
                }
                continue;
            }
            let cfg = odr.cfg.lock().clone();
            let now_written = odr.written.load(Ordering::Relaxed);
            if now_written != written {
                written = now_written;
                told = None;
            }
            let t = told.get_or_insert_with(|| Told { off: odr.written_off.lock().clone(), on: BTreeSet::new() });
            // stations off the list and back on it
            let want: BTreeSet<u32> = rt.hidden.lock().clone();
            for s in &cfg.services {
                let (sid, off) = (s.sid.0, want.contains(&s.sid.0));
                if off != t.off.contains(&sid) && remote.set(&export::service_uid(&s.id), "active", if off { "0" } else { "1" }).is_ok() {
                    if off {
                        t.off.insert(sid);
                    } else {
                        t.off.remove(&sid);
                    }
                }
            }
            // announcements: those that run, by the names of their entries in the config
            let now = Instant::now();
            let on: BTreeSet<String> = {
                let mut list = rt.announcements.lock();
                // ended a few seconds ago: gone
                list.retain(|x| x.ended_at.is_none_or(|e| e.elapsed() < Duration::from_secs(5)) && x.until + Duration::from_secs(5) > now);
                let subch = service_subch(&cfg);
                list.iter()
                    .filter(|x| x.ended_at.is_none() && x.until > now)
                    .filter_map(|x| {
                        let service = subch.iter().find(|(_, c)| *c == x.subch_id).map(|(s, _)| s.clone())?;
                        let kind = dabforge_mux::plan::ann_name(x.flags)?;
                        Some(export::announcement_uid(x.cluster, kind, &service))
                    })
                    .collect()
            };
            for name in on.difference(&t.on.clone()) {
                match remote.set(name, "active", "1") {
                    Ok(()) => {
                        t.on.insert(name.clone());
                    }
                    Err(e) => {
                        if tick % 40 == 0 {
                            eprintln!("mux {}: announcement {name}: {e}", odr.id);
                        }
                    }
                }
            }
            for name in t.on.clone().difference(&on) {
                if remote.set(name, "active", "0").is_ok() {
                    t.on.remove(name);
                }
            }
            if tick % 4 == 0 {
                read_stats(&odr, &cfg, &rt, &mut management);
            }
        }
    });
}

/// dBFS as the 16-bit peak the views show.
fn peak_of(db: Option<f64>) -> i16 {
    db.map_or(0, |d| (10f64.powf(d / 20.0) * 32767.0).clamp(0.0, 32767.0) as i16)
}

/// The statistics of the program into the view of the mux; what they say of an input from outside
/// into the queue the watcher reads for it.
fn read_stats(odr: &OdrRt, cfg: &Mux, rt: &MuxRt, management: &mut Ask) {
    let since = *odr.started.lock();
    let values: Option<serde_json::Value> = management.ask(&["values"]).ok().and_then(|r| r.first().and_then(|t| serde_json::from_str(t).ok()));
    let inputs = values.as_ref().and_then(|v| v.get("values"));
    let now = Instant::now();
    let mut subs = Vec::new();
    for s in &cfg.subchannels {
        let stat = inputs.and_then(|i| i.get(export::subchannel_uid(&s.id))).and_then(|v| v.get("inputstat"));
        let num = |k: &str| stat.and_then(|x| x.get(k)).and_then(serde_json::Value::as_f64);
        let level = (peak_of(num("peak_left")), peak_of(num("peak_right")));
        let streaming = stat.and_then(|x| x.get("state")).and_then(serde_json::Value::as_str).is_some_and(|st| st.starts_with("Streaming") || st.starts_with("Silent"));
        let frame_len = (s.bitrate as usize * 3).max(1);
        // an input from outside: what the program sees of it is all that is known
        let outside = matches!(s.input, Input::Zmq { .. } | Input::Edi { .. } | Input::Encoder { external_zmq: Some(_), .. });
        let queues = odr.queues.lock().clone();
        if let Some((_, q)) = queues.iter().find(|(id, _)| *id == s.id).filter(|_| outside) {
            let mut g = q.lock();
            g.level = level;
            if streaming {
                g.first_frame.get_or_insert(now);
                g.last_frame = Some(now);
                if level.0.max(level.1) > 100 {
                    g.last_sound = Some(now);
                }
            }
        }
        subs.push(SubView {
            id: s.id.clone(),
            subch_id: s.subch_id,
            frames: since.map_or(0, |t| t.elapsed().as_millis() as u64 / 24),
            underruns: num("num_underruns").unwrap_or(0.0) as u64,
            dropped: num("num_overruns").unwrap_or(0.0) as u64,
            buffered: num("max_fill").map_or(0, |b| b as usize / frame_len),
            level: queues.iter().find(|(id, _)| *id == s.id).map_or(level, |(_, q)| q.lock().level),
        });
    }
    let mut g = rt.stats.lock();
    g.frames = since.map_or(0, |t| t.elapsed().as_millis() as u64 / 24);
    g.subs = subs;
}

/// Moves the running ODR-DabMux to `m`: without a restart (the change is announced to receivers
/// and applies in about six seconds, the stations that stay play on), or, for what ODR-DabMux
/// cannot change while it runs (the ensemble id, the ECC, the outputs, the time stamps), started
/// again.
pub(super) fn change(rt: &MuxRt, odr: &Arc<OdrRt>, m: &Mux, w: &mut Wiring, later: &mut Later, lines: &mut Vec<String>) -> MuxRt {
    if wanted(m).is_none() {
        // DABforge's own multiplexer from now on
        rt.stop();
        lines.push(format!("{}: made by DABforge's own multiplexer now (a gap of about a second on every station)", m.label));
        return match super::start(m, w) {
            Ok(n) => n,
            Err(e) => {
                w.problem(format!("mux {}: {e}", m.id));
                rt.clone()
            }
        };
    }
    let mut next = rt.clone();
    if *m == rt.cfg {
        for s in &rt.subs {
            keep(s, w);
        }
        return next;
    }
    let old = rt.cfg.clone();
    let mut feeds = odr.feeds.lock().clone();
    let mut subs = Vec::new();
    let mut gone: Vec<SubRt> = Vec::new();
    for s in &m.subchannels {
        match rt.subs.iter().find(|x| x.cfg.id == s.id) {
            Some(x) if x.cfg == *s => {
                keep(x, w);
                subs.push(x.clone());
            }
            was => {
                gone.extend(was.cloned());
                let (feed, sub) = feed_sub(&m.id, s, &odr.dir, w);
                feeds.insert(s.id.clone(), feed);
                subs.push(sub);
            }
        }
    }
    gone.extend(rt.subs.iter().filter(|x| !m.subchannels.iter().any(|s| s.id == x.cfg.id)).cloned());
    feeds.retain(|id, _| m.subchannels.iter().any(|s| &s.id == id));
    let off: BTreeSet<u32> = rt.hidden.lock().union(&rt.manual_off.lock()).copied().collect();
    if let Err(e) = odr.write(m, &feeds, &off) {
        w.problem(format!("mux {}: {e}", m.id));
        return next;
    }
    *odr.feeds.lock() = feeds;
    *odr.cfg.lock() = m.clone();
    let restart = old.eid != m.eid
        || old.ecc != m.ecc
        || old.outputs != m.outputs
        || old.tist != m.tist
        || old.tist_offset_ms != m.tist_offset_ms
        || old.tai_utc_s != m.tai_utc_s
        || old.local_time_offset != m.local_time_offset;
    if restart {
        // the control thread starts it again with the new config
        odr.kill();
        lines.push(format!("{}: ODR-DabMux starts again with the changed config (about a second of silence on every station)", m.label));
    } else {
        let asked = Ask::new(&odr.remote).map_err(|e| e.to_string()).and_then(|mut a| {
            a.set("mux", "reconfigure", "1")?;
            // how it went: refused (the config could not be used; the mux goes on as it was) or on its way
            std::thread::sleep(Duration::from_millis(300));
            Ok(a.ask(&["get", "mux", "reconfigure"]).ok().and_then(|r| r.into_iter().next()).unwrap_or_default())
        });
        match asked {
            Ok(status) if status.starts_with("refused") => w.problem(format!("mux {}: ODR-DabMux {status}", m.id)),
            Ok(_) => {
                later.after_frames(260);
                lines.push(format!("{}: changed; receivers are told and follow in about 6 s, the stations that stay play on", m.label));
            }
            Err(e) => w.problem(format!("mux {}: the remote control of ODR-DabMux: {e}", m.id)),
        }
    }
    // what fed the sub-channels that end: until they have ended
    for o in gone {
        later.push(move || o.stop.store(true, Ordering::Relaxed));
    }
    let new = awaited_of(m.services.iter().filter(|s| !old.services.iter().any(|o| o.sid == s.sid)));
    rt.awaited.lock().extend(new.iter().copied());
    rt.hidden.lock().extend(new);
    *rt.manual_off.lock() = m.services.iter().filter(|s| !s.enabled).map(|s| s.sid.0).collect();
    next.queues = subs.iter().filter_map(|s| Some((s.cfg.id.clone(), s.queue.clone()?))).collect();
    *odr.queues.lock() = next.queues.clone();
    next.cfg = m.clone();
    next.subs = subs;
    next.service_subch = service_subch(m);
    next.alarm = m.alarm;
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_is_given_out_once() {
        let ports: Vec<u16> = (0..200).map(|_| free_port()).collect();
        let distinct: BTreeSet<u16> = ports.iter().copied().collect();
        assert_eq!(distinct.len(), ports.len(), "a port given out twice");
        assert!(!distinct.contains(&0));
    }
}
