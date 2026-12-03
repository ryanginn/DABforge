//! A station going out to a partner's mux: the frames of one encoder output, sent on as EDI over
//! TCP (DABforge connects, as an ODR-DabMux input wants it, or the partner connects) or as ZeroMQ
//! (the form of ODR-AudioEnc's `-o`, to a mux that listens).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::Serialize;

use crate::sti;

/// What an encoder gives out at once: a DAB+ superframe (five frames) or one MP2 frame.
pub struct Chunk {
    pub data: Vec<u8>,
    /// bytes of one 24 ms frame of the sub-channel
    pub frame_len: usize,
    /// peaks of the left and the right channel
    pub levels: (i16, i16),
}

/// Fan-out of one encoder output to those who send it on.
#[derive(Clone, Default)]
pub struct Feed {
    subs: Arc<Mutex<Vec<SyncSender<Arc<Chunk>>>>>,
}

impl Feed {
    /// Never waits: a sender that cannot keep up loses the chunk.
    pub fn push(&self, data: &[u8], frame_len: usize, levels: (i16, i16)) {
        let mut subs = self.subs.lock();
        if subs.is_empty() {
            return;
        }
        let chunk = Arc::new(Chunk { data: data.to_vec(), frame_len, levels });
        subs.retain(|tx| !matches!(tx.try_send(chunk.clone()), Err(TrySendError::Disconnected(_))));
    }

    /// Whether anyone sends it on (when no one does, its peaks need not be worked out).
    pub fn taken(&self) -> bool {
        !self.subs.lock().is_empty()
    }

    fn subscribe(&self) -> Receiver<Arc<Chunk>> {
        let (tx, rx) = sync_channel(64);
        self.subs.lock().push(tx);
        rx
    }
}

/// How a link to or from a partner is doing.
#[derive(Debug, Clone, Default, Serialize)]
pub struct LinkState {
    pub connected: bool,
    /// who is at the other end
    pub peer: Option<String>,
    /// frames of 24 ms sent or taken
    pub frames: u64,
    /// frames that could not go out or did not fit
    pub lost: u64,
    /// when the link came up (seconds since 1970)
    pub since: Option<u64>,
    /// when the last frame went through
    pub last: Option<u64>,
    /// kbps of what comes in
    pub bitrate: Option<u32>,
    /// how old a frame is when it gets here (ms), when the sender says its time
    pub delay_ms: Option<i64>,
    /// the program at the other end, when it says so
    pub sender: Option<String>,
    pub error: Option<String>,
}

pub type SharedState = Arc<Mutex<LinkState>>;

pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) fn connect(to: &str) -> std::io::Result<TcpStream> {
    let addr = to.to_socket_addrs()?.next().ok_or_else(|| std::io::Error::other(format!("{to}: no address")))?;
    let s = TcpStream::connect_timeout(&addr, Duration::from_secs(4))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// "tcp://host:port" and "host:port" alike.
pub(crate) fn host_port(uri: &str) -> String {
    uri.trim().trim_start_matches("tcp://").replace('*', "0.0.0.0")
}

/// The chunks of an encoder as AF packets, with the frame count and the time going on.
struct Packets {
    seq: u16,
    dlfc: u16,
    clock: sti::Clock,
    started: Instant,
    name: String,
}

impl Packets {
    fn new() -> Self {
        Packets { seq: 0, dlfc: 0, clock: sti::Clock::at(unix_ms()), started: Instant::now(), name: format!("DABforge {}", env!("CARGO_PKG_VERSION")) }
    }

    /// The packets of a chunk in one piece, and how many frames they are.
    fn of(&mut self, c: &Chunk) -> (Vec<u8>, u64) {
        // the encoder runs on its own count of time: back to the clock when the two part by much
        if self.clock.unix_ms().abs_diff(unix_ms()) > 500 {
            self.clock = sti::Clock::at(unix_ms());
        }
        let mut out = Vec::with_capacity(c.data.len() + 5 * 96);
        let mut n = 0;
        for data in c.data.chunks(c.frame_len.max(1)) {
            let f =
                sti::Frame { dlfc: self.dlfc, time: Some(self.clock.step()), data: data.to_vec(), levels: Some(c.levels), sender: Some((self.name.clone(), self.started.elapsed().as_secs() as u32)) };
            out.extend(sti::write(self.seq, &f));
            self.seq = self.seq.wrapping_add(1);
            self.dlfc = (self.dlfc + 1) % 5000;
            n += 1;
        }
        (out, n)
    }
}

fn next_chunk(rx: &Receiver<Arc<Chunk>>, stop: &AtomicBool) -> Option<Arc<Chunk>> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(c) => return Some(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// EDI to a mux that listens ("host:port"): connected again and again while it is away.
pub fn edi_connect(to: &str, feed: &Feed, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let rx = feed.subscribe();
    let to = host_port(to);
    std::thread::Builder::new().name(format!("give {to}")).spawn(move || {
        let mut packets = Packets::new();
        let mut conn: Option<TcpStream> = None;
        let mut try_at = Instant::now();
        while let Some(chunk) = next_chunk(&rx, &stop) {
            if conn.is_none() && Instant::now() >= try_at {
                match connect(&to) {
                    Ok(s) => {
                        let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut st = state.lock();
                        st.connected = true;
                        st.peer = s.peer_addr().ok().map(|a| a.to_string());
                        st.since = Some(unix_now());
                        st.error = None;
                        conn = Some(s);
                    }
                    Err(e) => {
                        state.lock().error = Some(format!("{to}: {e}"));
                        try_at = Instant::now() + Duration::from_secs(3);
                    }
                }
            }
            // the count and the time go on while nobody takes the frames
            let (bytes, n) = packets.of(&chunk);
            let sent = conn.as_mut().map(|s| s.write_all(&bytes));
            let mut st = state.lock();
            match sent {
                Some(Ok(())) => {
                    st.frames += n;
                    st.last = Some(unix_now());
                }
                Some(Err(e)) => {
                    st.connected = false;
                    st.since = None;
                    st.error = Some(format!("{to}: {e}"));
                    st.lost += n;
                    conn = None;
                    try_at = Instant::now() + Duration::from_secs(3);
                }
                None => {}
            }
        }
    })?;
    Ok(())
}

/// EDI to partners that connect here: every one allowed gets the frames.
pub fn edi_listen(listen: &str, allow: Vec<String>, feed: &Feed, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let rx = feed.subscribe();
    let listen = host_port(listen);
    let listener = TcpListener::bind(&listen)?;
    listener.set_nonblocking(true)?;
    let clients: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
    let (cl, st, sp, name) = (clients.clone(), state.clone(), stop.clone(), listen.clone());
    std::thread::Builder::new().name(format!("give-accept {listen}")).spawn(move || {
        while !sp.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((s, from)) => {
                    if !dabforge_config::partner::allowed(&allow, from.ip()) {
                        st.lock().error = Some(format!("{} tried to connect: not an address of this partner", from.ip()));
                        continue;
                    }
                    let _ = s.set_nonblocking(false);
                    let _ = s.set_nodelay(true);
                    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                    cl.lock().push(s);
                    let mut g = st.lock();
                    g.connected = true;
                    g.since.get_or_insert_with(unix_now);
                    g.error = None;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(200)),
                Err(e) => {
                    st.lock().error = Some(format!("{name}: {e}"));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    })?;
    std::thread::Builder::new().name(format!("give {listen}")).spawn(move || {
        let mut packets = Packets::new();
        while let Some(chunk) = next_chunk(&rx, &stop) {
            let (bytes, n) = packets.of(&chunk);
            let mut cl = clients.lock();
            cl.retain_mut(|s| s.write_all(&bytes).is_ok());
            let peers: Vec<String> = cl.iter().filter_map(|s| s.peer_addr().ok()).map(|a| a.ip().to_string()).collect();
            drop(cl);
            let mut st = state.lock();
            st.connected = !peers.is_empty();
            if peers.is_empty() {
                st.since = None;
                st.peer = None;
            } else {
                st.peer = Some(peers.join(", "));
                st.frames += n;
                st.last = Some(unix_now());
            }
        }
    })?;
    Ok(())
}

/// The greeting of ZMTP 3.0 with the NULL mechanism, and the READY command of a PUB socket.
fn zmtp_hello() -> Vec<u8> {
    let mut g = vec![0xFF, 0, 0, 0, 0, 0, 0, 0, 1, 0x7F, 3, 0];
    g.extend_from_slice(b"NULL\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
    g.push(0); // not a server
    g.extend_from_slice(&[0; 31]);
    let mut ready = b"\x05READY\x0bSocket-Type".to_vec();
    ready.extend_from_slice(&3u32.to_be_bytes());
    ready.extend_from_slice(b"PUB");
    g.push(0x04); // a command, short
    g.push(ready.len() as u8);
    g.extend(ready);
    g
}

/// One message of one part.
fn zmtp_message(body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(body.len() + 9);
    if body.len() < 256 {
        m.extend_from_slice(&[0x00, body.len() as u8]);
    } else {
        m.push(0x02);
        m.extend_from_slice(&(body.len() as u64).to_be_bytes());
    }
    m.extend_from_slice(body);
    m
}

/// The message of ODR-AudioEnc for a mux: version 1, the encoder (1 DAB+, 2 MP2), the size and
/// the peaks, little-endian, then the superframe.
pub fn zmq_audio(data: &[u8], levels: (i16, i16), mp2: bool) -> Vec<u8> {
    let mut m = Vec::with_capacity(12 + data.len());
    m.extend_from_slice(&1u16.to_le_bytes());
    m.extend_from_slice(&(if mp2 { 2u16 } else { 1 }).to_le_bytes());
    m.extend_from_slice(&(data.len() as u32).to_le_bytes());
    m.extend_from_slice(&levels.0.to_le_bytes());
    m.extend_from_slice(&levels.1.to_le_bytes());
    m.extend_from_slice(data);
    m
}

fn zmq_open(to: &str, alive: &Arc<AtomicBool>) -> std::io::Result<TcpStream> {
    let mut s = connect(to)?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    s.set_read_timeout(Some(Duration::from_secs(4)))?;
    s.write_all(&zmtp_hello())?;
    // their greeting: the signature and the version say whether a ZeroMQ socket answers
    let mut g = [0u8; 64];
    s.read_exact(&mut g)?;
    if g[0] != 0xFF || g[9] != 0x7F || g[10] < 3 {
        return Err(std::io::Error::other("not a ZeroMQ socket of version 3"));
    }
    // what comes after (their READY, the subscription) is read and left: a publisher sends to all
    let mut r = s.try_clone()?;
    r.set_read_timeout(None)?;
    let alive = alive.clone();
    alive.store(true, Ordering::Relaxed);
    std::thread::Builder::new().name("zmq-read".into()).spawn(move || {
        let mut buf = [0u8; 512];
        while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
        alive.store(false, Ordering::Relaxed);
    })?;
    Ok(s)
}

/// ZeroMQ to a mux that listens ("tcp://host:port"): a PUB socket that connects, one superframe a
/// message, as ODR-AudioEnc sends with `-o`.
pub fn zmq_connect(to: &str, mp2: bool, feed: &Feed, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let rx = feed.subscribe();
    let to = host_port(to);
    std::thread::Builder::new().name(format!("give-zmq {to}")).spawn(move || {
        let mut conn: Option<TcpStream> = None;
        let alive = Arc::new(AtomicBool::new(false));
        let mut try_at = Instant::now();
        while let Some(chunk) = next_chunk(&rx, &stop) {
            if conn.is_some() && !alive.load(Ordering::Relaxed) {
                conn = None;
                let mut st = state.lock();
                st.connected = false;
                st.since = None;
                st.error = Some(format!("{to}: the mux closed the connection"));
                try_at = Instant::now() + Duration::from_secs(3);
            }
            if conn.is_none() && Instant::now() >= try_at {
                match zmq_open(&to, &alive) {
                    Ok(s) => {
                        let mut st = state.lock();
                        st.connected = true;
                        st.peer = s.peer_addr().ok().map(|a| a.to_string());
                        st.since = Some(unix_now());
                        st.error = None;
                        conn = Some(s);
                    }
                    Err(e) => {
                        state.lock().error = Some(format!("{to}: {e}"));
                        try_at = Instant::now() + Duration::from_secs(3);
                    }
                }
            }
            let n = (chunk.data.len() / chunk.frame_len.max(1)) as u64;
            // DAB+: one superframe a message; MP2: one frame a message, as ODR-DabMux takes it
            let messages: Vec<u8> = if mp2 {
                chunk.data.chunks(chunk.frame_len.max(1)).flat_map(|f| zmtp_message(&zmq_audio(f, chunk.levels, true))).collect()
            } else {
                zmtp_message(&zmq_audio(&chunk.data, chunk.levels, false))
            };
            let sent = conn.as_mut().map(|s| s.write_all(&messages));
            let mut st = state.lock();
            match sent {
                Some(Ok(())) => {
                    st.frames += n;
                    st.last = Some(unix_now());
                }
                Some(Err(e)) => {
                    st.connected = false;
                    st.since = None;
                    st.error = Some(format!("{to}: {e}"));
                    st.lost += n;
                    conn = None;
                    try_at = Instant::now() + Duration::from_secs(3);
                }
                None => {}
            }
        }
    })?;
    Ok(())
}
