//! Sub-channel inputs: ZeroMQ from odr-audioenc (its SUB side, bound like ODR-DabMux does), packet
//! data from a file, silence for tests.

use std::collections::VecDeque;
use std::sync::Arc;

use parking_lot::Mutex;

use crate::SubInput;

/// Frames of one sub-channel waiting for the mux, with prebuffering after an underrun.
#[derive(Default)]
pub struct Queue {
    frames: VecDeque<Vec<u8>>,
    max: usize,
    prebuffer: usize,
    filling: bool,
    /// frames that belong together (the five of a DAB+ superframe): thrown away and left out
    /// only as many at a time, so that what follows is still in step
    group: usize,
    /// frames not given since the queue ran empty
    missed: usize,
    /// nothing was read from it yet
    unread: bool,
    pub received: u64,
    pub dropped: u64,
    /// audio levels, 0..32767: as the encoder reports them (odr-audioenc ZMQ header), or as heard
    /// by whoever fills the queue
    pub level: (i16, i16),
    pub first_frame: Option<std::time::Instant>,
    pub last_frame: Option<std::time::Instant>,
    /// last time its sound was above silence (-50 dBFS), as its encoder reports it or as it was
    /// heard by whoever fills the queue
    pub last_sound: Option<std::time::Instant>,
}

pub type SharedQueue = Arc<Mutex<Queue>>;

pub fn queue(max: usize, prebuffer: usize) -> SharedQueue {
    queue_of(max, prebuffer, 1)
}

/// A queue for frames that belong together `group` at a time (5: the superframes of DAB+).
pub fn queue_of(max: usize, prebuffer: usize, group: usize) -> SharedQueue {
    let group = group.max(1);
    Arc::new(Mutex::new(Queue { max: max.max(2 * group), prebuffer: prebuffer.min(max), filling: true, unread: true, group, ..Default::default() }))
}

impl Queue {
    /// Every frame waiting, taken out: for whoever hands them on as they come (to ODR-DabMux).
    pub fn take_all(&mut self) -> Vec<Vec<u8>> {
        self.unread = false;
        self.frames.drain(..).collect()
    }

    pub fn push(&mut self, f: Vec<u8>) {
        self.received += 1;
        let now = std::time::Instant::now();
        self.first_frame.get_or_insert(now);
        self.last_frame = Some(now);
        if self.frames.len() >= self.max {
            // the sender is faster than the mux: a whole group goes, the rest stays in step
            for _ in 0..self.group.max(1) {
                self.frames.pop_front();
                self.dropped += 1;
            }
        }
        self.frames.push_back(f);
    }
}

pub struct QueueInput(pub SharedQueue);

impl SubInput for QueueInput {
    fn frame(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut q = self.0.lock();
        if q.unread {
            // it may have filled up while it waited for its sub-channel to begin: what is older
            // than the buffer it is meant to keep goes, so it starts no later than the others
            q.unread = false;
            let group = q.group.max(1);
            while q.frames.len() >= q.prebuffer.max(1) + group {
                q.frames.drain(..group);
            }
        }
        if q.filling {
            // back in after whole groups only: a receiver in step stays in step
            if q.frames.len() < q.prebuffer.max(1) || q.missed % q.group.max(1) != 0 {
                q.missed += 1;
                return None;
            }
            q.filling = false;
            q.missed = 0;
        }
        match q.frames.pop_front() {
            Some(f) if f.len() == len => Some(f),
            Some(_) => None,
            None => {
                q.filling = true;
                q.missed = 1;
                None
            }
        }
    }

    fn buffered(&self) -> usize {
        self.0.lock().frames.len()
    }

    fn dropped(&self) -> u64 {
        self.0.lock().dropped
    }
}

/// The frames of one message of an encoder, and its audio levels (left, right).
pub type Split = (Vec<Vec<u8>>, (i16, i16));

/// Split a message of odr-audioenc (12 byte header + a DAB+ superframe of five CIFs, or MP2 frames)
/// into 24 ms frames of `frame_len` bytes.
pub fn split_audioenc(msg: &[u8], frame_len: usize) -> Option<Split> {
    if msg.len() < 12 || frame_len == 0 {
        return None;
    }
    let version = u16::from_le_bytes([msg[0], msg[1]]);
    let size = u32::from_le_bytes([msg[4], msg[5], msg[6], msg[7]]) as usize;
    let levels = (i16::from_le_bytes([msg[8], msg[9]]), i16::from_le_bytes([msg[10], msg[11]]));
    if version != 1 || msg.len() < 12 + size || size % frame_len != 0 {
        return None;
    }
    Some((msg[12..12 + size].chunks(frame_len).map(|c| c.to_vec()).collect(), levels))
}

/// ZeroMQ SUB socket bound on `uri` ("tcp://*:9001"), filling `q` with frames of `frame_len`
/// until `stop` is set.
pub fn spawn_zmq(uri: &str, frame_len: usize, q: SharedQueue, stop: Arc<std::sync::atomic::AtomicBool>) -> std::io::Result<()> {
    spawn_zmq_to(uri, frame_len, stop, move |frames, levels| {
        let mut g = q.lock();
        g.level = levels;
        if levels.0.max(levels.1) > 100 {
            g.last_sound = Some(std::time::Instant::now());
        }
        for f in frames {
            g.push(f);
        }
    })
}

/// The same, the frames of every message (with the peaks of its sound) given to `on`.
pub fn spawn_zmq_to(uri: &str, frame_len: usize, stop: Arc<std::sync::atomic::AtomicBool>, on: impl Fn(Vec<Vec<u8>>, (i16, i16)) + Send + 'static) -> std::io::Result<()> {
    let bind = if uri.contains("://") { uri.replace("tcp://*", "tcp://0.0.0.0") } else { format!("tcp://{uri}") };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    std::thread::Builder::new().name(format!("zmq {bind}")).spawn(move || {
        rt.block_on(async move {
            use zeromq::{Socket, SocketRecv};
            let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);
            let mut told = false;
            while !stopped() {
                let mut s = zeromq::SubSocket::new();
                if let Err(e) = s.bind(&bind).await {
                    // the address may still be held by what this one replaces: soon again
                    if !told {
                        eprintln!("ZMQ input {bind}: {e}");
                        told = true;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    continue;
                }
                told = false;
                let _ = s.subscribe("").await;
                while !stopped() {
                    match tokio::time::timeout(std::time::Duration::from_millis(250), s.recv()).await {
                        Err(_) => {}
                        Ok(Ok(m)) => {
                            let bytes: Vec<u8> = m.into_vec().iter().flat_map(|b| b.iter().copied()).collect();
                            if let Some((frames, levels)) = split_audioenc(&bytes, frame_len) {
                                on(frames, levels);
                            }
                        }
                        Ok(Err(e)) => {
                            eprintln!("ZMQ input {bind}: {e}");
                            break;
                        }
                    }
                }
            }
        })
    })?;
    Ok(())
}

/// Packet data from a file (SPI, Journaline), looped; read again at every loop so changes go out.
pub struct FileInput {
    path: String,
    data: Vec<u8>,
    pos: usize,
}

impl FileInput {
    pub fn new(path: &str) -> Self {
        Self { path: path.to_string(), data: Vec::new(), pos: 0 }
    }
}

impl SubInput for FileInput {
    fn frame(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            if self.pos >= self.data.len() {
                self.data = std::fs::read(&self.path).unwrap_or_default();
                self.pos = 0;
                if self.data.is_empty() {
                    return None;
                }
            }
            let n = (len - out.len()).min(self.data.len() - self.pos);
            out.extend_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
        }
        Some(out)
    }
}
