//! Audio of one source: an Icecast / HTTP stream (MP3, AAC or FLAC, the last one bare or in Ogg),
//! or an HLS playlist of MP3 or AAC (not a good input for DAB, see `hls`), decoded to 48 kHz stereo, played out a fixed delay behind the live edge; levels, silence and
//! the title as heard (from ICY blocks or the comments of the stream). Backup URLs take over when
//! the main stream fails and give way again once it is back.

pub mod frames;
mod hls;
pub mod loudness;
mod ogg;

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use magicdab_codecs::aac::AacDecoder;
use magicdab_codecs::mp2::Mp2Decoder;
use magicdab_codecs::resample::Resampler;
use parking_lot::Mutex;

pub const RATE: u32 = 48_000;

/// Samples (interleaved stereo f32 at 48 kHz) received and not played yet, with the titles of the stream at
/// the sample position where they arrived.
#[derive(Default)]
pub struct Ring {
    samples: VecDeque<f32>,
    /// (sample index counted from the start, title)
    titles: VecDeque<(u64, String)>,
    /// sample index of samples[0]
    head: u64,
    pub connected: bool,
    pub url: String,
    pub error: Option<String>,
    pub codec: String,
    pub received_frames: u64,
    pub reconnects: u64,
    /// which of the inputs plays: 0 the main stream, 1 the first backup, ...
    pub input: usize,
    /// why a backup plays, while one does
    pub backup_why: Option<String>,
    /// what is known of each input, the one that plays and the others
    pub inputs: Vec<InputState>,
    /// what happened to the inputs since this was last taken (a backup took over, the main stream
    /// came back), for the event log
    pub news: Vec<String>,
    /// when the stream in use set in: its first second brings the burst a server sends to a new
    /// listener, which the playout then leaves out in one jump
    since: Option<Instant>,
}

/// What is known of one input besides the one that plays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputState {
    /// the last thing seen of it ("silent for 20 s", "failed: ...", "has sound"); none while it
    /// plays, or when it has not been tried yet
    pub note: Option<String>,
    /// when that was seen (unix seconds)
    pub at: u64,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Ring {
    /// What was seen of the input `i`.
    fn note(&mut self, i: usize, text: Option<String>) {
        if let Some(s) = self.inputs.get_mut(i) {
            *s = InputState { note: text, at: unix_now() };
        }
    }
}

/// 0 to 1 and back without a corner: the shape of every fade.
fn ease(t: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * t.clamp(0.0, 1.0)).cos()
}

/// Frames a fade at a seam of the sound takes (another stream, a jump, a gap): 10 ms.
const FADE: usize = RATE as usize / 100;

impl Ring {
    fn push(&mut self, s: &[f32], max: usize) {
        self.samples.extend(s);
        let over = self.samples.len().saturating_sub(max);
        if over > 0 {
            self.samples.drain(..over);
            self.head += over as u64;
        }
    }

    /// The last frames in the ring fade out: what comes after them is another sound.
    fn fade_out_tail(&mut self) {
        let n = (2 * FADE).min(self.samples.len()) & !1;
        let start = self.samples.len() - n;
        for i in 0..n {
            self.samples[start + i] *= ease(1.0 - (i / 2 + 1) as f32 / (n / 2) as f32);
        }
    }

    fn title(&mut self, t: String) {
        let at = self.head + self.samples.len() as u64;
        self.titles.push_back((at, t));
        if self.titles.len() > 20 {
            self.titles.pop_front();
        }
    }

    pub fn fill_ms(&self) -> u64 {
        self.samples.len() as u64 * 1000 / (2 * RATE as u64)
    }
}

pub type SharedRing = Arc<Mutex<Ring>>;

fn parse_icy_title(meta: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(meta);
    let start = s.find("StreamTitle='")? + 13;
    let end = s[start..].find("';").map(|e| start + e).unwrap_or(s.len());
    Some(s[start..end].trim_end_matches('\0').trim().to_string())
}

enum Dec {
    /// MP3 or AAC, whichever the stream turns out to carry
    Unknown,
    Mpeg(Mp2Decoder),
    Aac(Option<AacDecoder>),
}

/// The stream without its ICY blocks; the titles in them go to the ring.
struct IcyReader<R: Read> {
    inner: R,
    metaint: usize,
    until_meta: usize,
    ring: SharedRing,
}

impl<R: Read> Read for IcyReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.metaint == 0 {
            return self.inner.read(out);
        }
        if self.until_meta == 0 {
            // a length byte, then that many times 16 bytes
            let mut len = [0u8; 1];
            self.inner.read_exact(&mut len)?;
            let mut meta = vec![0u8; len[0] as usize * 16];
            self.inner.read_exact(&mut meta)?;
            if let Some(t) = parse_icy_title(&meta) {
                self.ring.lock().title(t);
            }
            self.until_meta = self.metaint;
        }
        let n = out.len().min(self.until_meta);
        let n = self.inner.read(&mut out[..n])?;
        self.until_meta -= n;
        Ok(n)
    }
}

/// Level (dBFS) under which a second of a stream counts as silence.
const SILENT_DB: f64 = -50.0;

/// Seconds of one connection's audio as they came in.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct Levels {
    /// seconds of audio so far
    pub(crate) seconds: u32,
    /// silent seconds in a row up to now
    pub(crate) silent_s: u32,
    /// seconds with sound
    pub(crate) loud_s: u32,
}

/// Why a connection gave way while its stream still ran.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Why {
    /// silent too long: the next input takes over
    Silent,
    /// a backup plays and the main stream has sound again
    MainBack,
    /// a probe of the main stream heard enough
    Heard,
}

/// One connection of an input: when it gives way.
pub(crate) struct Conn<'a> {
    /// set: the reading stops at the next piece of audio
    leave: AtomicBool,
    stop: &'a AtomicBool,
    /// after every second of audio: why to give way now, if so
    judge: Box<dyn Fn(Levels) -> Option<Why> + 'a>,
    why: Mutex<Option<Why>>,
    levels: Mutex<Levels>,
}

impl<'a> Conn<'a> {
    fn new(stop: &'a AtomicBool, judge: impl Fn(Levels) -> Option<Why> + 'a) -> Self {
        Self { leave: AtomicBool::new(false), stop, judge: Box::new(judge), why: Mutex::new(None), levels: Mutex::default() }
    }

    fn second(&self, l: Levels) {
        *self.levels.lock() = l;
        let mut why = self.why.lock();
        if why.is_none() {
            *why = (self.judge)(l);
            if why.is_some() {
                self.leave.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// Decoded audio on its way into the ring: made stereo, brought to 48 kHz, measured second by
/// second. The first frames of a stream fade in, and what the ring holds of the stream before
/// fades out: two streams never meet in a step, which is heard as a click.
pub(crate) struct Sink<'a> {
    ring: &'a SharedRing,
    max_samples: usize,
    resampler: Option<(u32, Resampler)>,
    stereo: Vec<f32>,
    out48: Vec<f32>,
    /// frames of this stream faded in so far
    faded: usize,
    conn: Option<&'a Conn<'a>>,
    /// the second being measured: energy, frames
    acc: (f64, usize),
    levels: Levels,
    /// what the stream comes in, after the name of its codec (" over HLS")
    over: &'static str,
}

impl<'a> Sink<'a> {
    pub(crate) fn new(ring: &'a SharedRing, max_samples: usize) -> Self {
        Self { ring, max_samples, resampler: None, stereo: Vec::new(), out48: Vec::new(), faded: 0, conn: None, acc: (0.0, 0), levels: Levels::default(), over: "" }
    }

    fn watched(ring: &'a SharedRing, max_samples: usize, conn: &'a Conn<'a>) -> Self {
        Self { conn: Some(conn), ..Self::new(ring, max_samples) }
    }

    /// One decoded frame: interleaved samples of `channels` channels at `rate`.
    pub(crate) fn push(&mut self, pcm: &[f32], rate: u32, channels: usize) {
        if pcm.is_empty() || rate == 0 || channels == 0 {
            return;
        }
        if channels != 2 {
            self.stereo.clear();
            if channels == 1 {
                self.stereo.extend(pcm.iter().flat_map(|&s| [s, s]));
            } else {
                self.stereo.extend(pcm.chunks_exact(channels).flat_map(|f| [f[0], f[1]]));
            }
        }
        let pcm: &[f32] = if channels == 2 { pcm } else { &self.stereo };
        let mut out = std::mem::take(&mut self.out48);
        out.clear();
        if rate == RATE {
            out.extend_from_slice(pcm);
        } else {
            if self.resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                self.resampler = Some((rate, Resampler::new(rate, RATE)));
            }
            if let Some((_, r)) = self.resampler.as_mut() {
                r.process(pcm, &mut out);
            }
        }
        self.measure(&out);
        let first = self.faded == 0 && !out.is_empty();
        for f in out.chunks_exact_mut(2).take(FADE.saturating_sub(self.faded)) {
            let w = ease(self.faded as f32 / FADE as f32);
            f[0] *= w;
            f[1] *= w;
            self.faded += 1;
        }
        {
            let mut g = self.ring.lock();
            if first {
                g.fade_out_tail();
                g.since = Some(Instant::now());
                let i = g.input;
                g.note(i, None);
            }
            g.received_frames += 1;
            g.push(&out, self.max_samples);
        }
        self.out48 = out;
        if let Some(c) = self.conn {
            if c.stop.load(Ordering::Relaxed) {
                c.leave.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Level and silence of every whole second of the stream as it comes in.
    fn measure(&mut self, out: &[f32]) {
        for f in out.chunks_exact(2) {
            self.acc.0 += f64::from(f[0] * f[0] + f[1] * f[1]) / 2.0;
            self.acc.1 += 1;
            if self.acc.1 < RATE as usize {
                continue;
            }
            let db = 10.0 * (self.acc.0 / f64::from(RATE)).max(1e-18).log10();
            self.acc = (0.0, 0);
            let l = &mut self.levels;
            l.seconds += 1;
            if db < SILENT_DB {
                l.silent_s += 1;
            } else {
                l.silent_s = 0;
                l.loud_s += 1;
            }
            if let Some(c) = self.conn {
                c.second(self.levels);
            }
        }
    }

    pub(crate) fn title(&self, t: String) {
        self.ring.lock().title(t);
    }

    pub(crate) fn codec(&self, name: &str) {
        self.ring.lock().codec = format!("{name}{}", self.over);
    }
}

/// Whether a frame starts at the head of the bytes, as far as they tell.
enum Probe {
    /// its length and the length of its header
    Frame(usize, usize),
    /// too few bytes to tell
    More,
    No,
}

/// A frame counts when the next one starts right behind it and is of the same kind: two bytes
/// that look like a sync word turn up in any data.
fn probe_mpeg(b: &[u8]) -> Probe {
    if b.len() < 4 {
        return Probe::More;
    }
    let Some(len) = frames::mpeg_frame_len(b) else { return Probe::No };
    if b.len() < len + 4 {
        return Probe::More;
    }
    let next = &b[len..];
    if frames::mpeg_frame_len(next).is_some() && next[1] & 0xFE == b[1] & 0xFE && next[2] & 0x0C == b[2] & 0x0C {
        Probe::Frame(len, 0)
    } else {
        Probe::No
    }
}

fn probe_adts(b: &[u8]) -> Probe {
    if b.len() < 7 {
        return Probe::More;
    }
    let Some((len, header)) = frames::adts_frame_len(b) else { return Probe::No };
    if b.len() < len + 2 {
        return Probe::More;
    }
    if b[len] == 0xFF && b[len + 1] & 0xF6 == 0xF0 {
        Probe::Frame(len, header)
    } else {
        Probe::No
    }
}

/// So much of a stream without a single frame in it: it is not one of ours.
const LOST_AFTER: usize = 512 * 1024;

/// MP3 or AAC (ADTS) frames out of `reader` into the sink until the stream ends or `stop`.
fn read_frames(mut reader: impl Read, mut dec: Dec, sink: &mut Sink, stop: &AtomicBool) -> Result<(), String> {
    let mut buf = vec![0u8; 16 * 1024];
    let mut audio: Vec<u8> = Vec::new();
    let mut pcm: Vec<f32> = Vec::new();
    let mut skipped = 0usize;
    while !stop.load(Ordering::Relaxed) {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("stream ended".into());
        }
        audio.extend_from_slice(&buf[..n]);
        // whole frames
        let mut pos = 0;
        loop {
            let rest = &audio[pos..];
            let probe = match &dec {
                Dec::Mpeg(_) => probe_mpeg(rest),
                Dec::Aac(_) => probe_adts(rest),
                Dec::Unknown => match (probe_adts(rest), probe_mpeg(rest)) {
                    (Probe::Frame(..), _) => {
                        dec = Dec::Aac(None);
                        sink.codec("AAC");
                        continue;
                    }
                    (_, Probe::Frame(..)) => {
                        dec = Dec::Mpeg(Mp2Decoder::new());
                        sink.codec("MPEG");
                        continue;
                    }
                    (Probe::No, Probe::No) => Probe::No,
                    _ => Probe::More,
                },
            };
            let (len, hdr) = match probe {
                Probe::Frame(len, hdr) => (len, hdr),
                Probe::More => break,
                Probe::No => {
                    pos += 1; // resync
                    skipped += 1;
                    continue;
                }
            };
            pcm.clear();
            let frame = &rest[..len];
            let decoded = match &mut dec {
                Dec::Mpeg(d) => d.decode(frame, &mut pcm).map(|i| (i.sample_rate, i.channels)),
                Dec::Aac(d) => {
                    if d.is_none() {
                        *d = AacDecoder::new(&frames::adts_asc(frame)).ok();
                    }
                    d.as_mut().and_then(|d| d.decode(&frame[hdr..], &mut pcm).ok()).map(|i| (i.sample_rate, i.channels))
                }
                Dec::Unknown => None,
            };
            pos += len;
            let Some((rate, channels)) = decoded else { continue };
            skipped = 0;
            sink.push(&pcm, rate, channels as usize);
        }
        audio.drain(..pos);
        if skipped > LOST_AFTER {
            return Err("no MP3 or AAC frames in the stream".into());
        }
    }
    Ok(())
}

/// FLAC as a stream of its own ("fLaC", the stream info, then frames) into the sink.
fn read_flac(reader: impl Read, sink: &mut Sink, stop: &AtomicBool) -> Result<(), String> {
    let mut flac = claxon::FlacReader::new(reader).map_err(|e| format!("FLAC: {e}"))?;
    let info = flac.streaminfo();
    if let Some(t) = ogg::title_of(flac.get_tag("artist").next(), flac.get_tag("title").next()) {
        sink.title(t);
    }
    let mut blocks = flac.blocks();
    let mut samples = Vec::new();
    let mut pcm = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        match blocks.read_next_or_eof(std::mem::take(&mut samples)) {
            Ok(Some(block)) => {
                ogg::interleave(&block, info.bits_per_sample, &mut pcm);
                sink.push(&pcm, info.sample_rate, 2);
                samples = block.into_buffer();
            }
            Ok(None) => return Err("stream ended".into()),
            Err(e) => return Err(format!("FLAC: {e}")),
        }
    }
    Ok(())
}

/// `${NAME}` in an address stands for the variable NAME of the environment DABforge runs in: an
/// address with a password in it need not be written into the config. The names that are not set.
pub fn unset_variables(address: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = address;
    while let Some((_, after)) = rest.split_once("${") {
        let Some((name, tail)) = after.split_once('}') else { break };
        if std::env::var(name).is_err() && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = tail;
    }
    out
}

/// The address with its `${NAME}` parts filled in from the environment.
fn with_environment(address: &str) -> Result<String, String> {
    if let Some(name) = unset_variables(address).first() {
        return Err(format!("the environment DABforge runs in has no {name}"));
    }
    let mut out = String::new();
    let mut rest = address;
    while let Some((before, after)) = rest.split_once("${") {
        out.push_str(before);
        match after.split_once('}') {
            Some((name, tail)) => {
                out.push_str(&std::env::var(name).unwrap_or_default());
                rest = tail;
            }
            None => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// Reads `url` into `ring` until the stream ends, an error happens or the connection gives way.
fn read_stream(url: &str, ring: &SharedRing, conn: &Conn, max_samples: usize) -> Result<(), String> {
    let stop = &conn.leave;
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout_read(Duration::from_secs(10)).build();
    let address = with_environment(url)?;
    // an error names the address as the config has it, not what the environment put into it
    let resp = agent.get(&address).set("Icy-MetaData", "1").call().map_err(|e| e.to_string().replace(&address, url))?;
    let metaint: usize = resp.header("icy-metaint").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let ctype = resp.header("content-type").unwrap_or("").to_ascii_lowercase();
    // where the server put it in the end: the addresses in a playlist count from there
    let at = resp.get_url().to_string();
    {
        let mut r = ring.lock();
        r.connected = true;
        r.url = url.to_string();
        r.error = None;
        r.codec = String::new();
    }
    let mut reader = IcyReader { inner: resp.into_reader(), metaint, until_meta: metaint, ring: ring.clone() };
    // what the stream is shows in its first bytes; the type the server names only says which
    // of MP3 and AAC to look for
    let mut head = [0u8; 4];
    reader.read_exact(&mut head).map_err(|_| "stream ended".to_string())?;
    if hls::is_playlist(&ctype, &head) {
        let mut text = head.to_vec();
        reader.take(1 << 20).read_to_end(&mut text).map_err(|e| e.to_string())?;
        let hls = hls::Hls::open(agent, at, String::from_utf8_lossy(&text).into_owned(), ring.clone(), &conn.leave, conn.stop)?;
        let mut sink = Sink::watched(ring, max_samples, conn);
        sink.over = " over HLS";
        return read_frames(hls, Dec::Unknown, &mut sink, stop);
    }
    let reader = std::io::Cursor::new(head).chain(reader);
    let mut sink = Sink::watched(ring, max_samples, conn);
    match &head {
        b"OggS" => ogg::read(reader, &mut sink, stop),
        b"fLaC" => {
            sink.codec("FLAC");
            read_flac(reader, &mut sink, stop)
        }
        _ if ["ogg", "flac", "opus", "vorbis"].iter().any(|k| ctype.contains(k)) => Err(format!("a stream of the type {ctype} that is not FLAC: MP3, AAC and FLAC are read")),
        _ if ctype.contains("aac") => {
            sink.codec("AAC");
            read_frames(reader, Dec::Aac(None), &mut sink, stop)
        }
        _ if ctype.contains("mpeg") || ctype.contains("mp3") => {
            sink.codec("MPEG");
            read_frames(reader, Dec::Mpeg(Mp2Decoder::new()), &mut sink, stop)
        }
        _ => read_frames(reader, Dec::Unknown, &mut sink, stop),
    }
}

/// Seconds the stream in use may be silent before the next input (a backup) takes over.
pub const SWITCH_AFTER_SILENT_S: u32 = 20;
/// While a backup plays, the main stream is listened to for so many seconds of its audio; it
/// takes over again when all of them but one have sound.
const PROBE_S: u32 = 5;

/// How quickly the inputs change: these times, shorter in the tests.
#[derive(Clone, Copy)]
struct Timing {
    /// silent seconds of the stream in use before the next one takes over
    silent_s: u32,
    /// how often the main stream is listened to while a backup plays
    probe_every: Duration,
    /// the pause once every input has failed in a row
    pause: Duration,
}

const TIMING: Timing = Timing { silent_s: SWITCH_AFTER_SILENT_S, probe_every: Duration::from_secs(60), pause: Duration::from_secs(3) };

/// Sleeps `d`, or less when `stop` is set meanwhile; false then.
fn sleep_unless(stop: &AtomicBool, d: Duration) -> bool {
    let until = Instant::now() + d;
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if now >= until {
            return true;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(200)));
    }
}

/// An address as it may be shown: without the login in it.
fn shown(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let host = &rest[..rest.find('/').unwrap_or(rest.len())];
    match host.rfind('@') {
        Some(at) => format!("{scheme}://***{}", &rest[at..]),
        None => url.to_string(),
    }
}

/// The input `i` in words.
fn name_of(i: usize) -> String {
    if i == 0 {
        "the main stream".into()
    } else {
        format!("backup {i}")
    }
}

/// Keeps the stream connected. The next input of `urls` takes over when the one in use fails or
/// stays silent SWITCH_AFTER_SILENT_S seconds (the last one stays, silent or not). While a backup
/// plays, the main stream is listened to every minute and takes over again once it has sound.
pub fn spawn_input(urls: Vec<String>, ring: SharedRing, stop: Arc<AtomicBool>, max_ms: u64) -> std::io::Result<()> {
    spawn_timed(urls, ring, stop, max_ms, TIMING)
}

fn spawn_timed(urls: Vec<String>, ring: SharedRing, stop: Arc<AtomicBool>, max_ms: u64, t: Timing) -> std::io::Result<()> {
    let max_samples = (max_ms * 2 * RATE as u64 / 1000) as usize;
    let main_back = Arc::new(AtomicBool::new(false));
    if urls.len() > 1 {
        let (main, ring, stop, back) = (urls[0].clone(), ring.clone(), stop.clone(), main_back.clone());
        std::thread::Builder::new().name("audio-probe".into()).spawn(move || probe_main(&main, &ring, &stop, &back, t.probe_every))?;
    }
    ring.lock().inputs = vec![InputState::default(); urls.len()];
    std::thread::Builder::new().name("audio-in".into()).spawn(move || {
        let mut idx = 0usize;
        // inputs that failed one after the other: when all have, a pause before the next round
        let mut failed = 0usize;
        while !stop.load(Ordering::Relaxed) && !urls.is_empty() {
            let at = idx;
            let last = at + 1 == urls.len();
            main_back.store(false, Ordering::Relaxed);
            ring.lock().input = at;
            let back = &main_back;
            let conn = Conn::new(&stop, move |l| {
                if !last && l.silent_s >= t.silent_s {
                    Some(Why::Silent)
                } else if at > 0 && back.load(Ordering::Relaxed) {
                    Some(Why::MainBack)
                } else {
                    None
                }
            });
            let started = Instant::now();
            let r = read_stream(&urls[at], &ring, &conn, max_samples);
            let why = *conn.why.lock();
            let mut g = ring.lock();
            g.connected = false;
            g.reconnects += 1;
            g.error = None;
            match why {
                Some(Why::Silent) => {
                    idx = at + 1;
                    failed = 0;
                    let text = format!("{} silent for {} s", name_of(at), t.silent_s);
                    g.note(at, Some(format!("silent for {} s", t.silent_s)));
                    g.news.push(format!("{text}, {} takes over ({})", name_of(idx), shown(&urls[idx])));
                    g.backup_why = Some(text);
                    continue;
                }
                Some(Why::MainBack) => {
                    idx = 0;
                    failed = 0;
                    g.news.push(format!("the main stream has sound again and takes over from {}", name_of(at)));
                    g.backup_why = None;
                    continue;
                }
                _ => {}
            }
            let err = r.err();
            if !stop.load(Ordering::Relaxed) {
                g.note(at, Some(format!("failed: {}", err.as_deref().map(shown).unwrap_or_default())));
            }
            // a stream that ran for a while gets another chance at once; else the next one
            if started.elapsed() < Duration::from_secs(30) {
                idx = (at + 1) % urls.len();
                failed += 1;
            } else {
                failed = 0;
            }
            if idx != at && !stop.load(Ordering::Relaxed) {
                let text = format!("{} failed: {}", name_of(at), err.as_deref().map(shown).unwrap_or_default());
                if idx > 0 {
                    g.news.push(format!("{text}, {} takes over ({})", name_of(idx), shown(&urls[idx])));
                    g.backup_why = Some(text);
                } else {
                    g.news.push(format!("{text}, the main stream is tried again"));
                    g.backup_why = None;
                }
            }
            g.error = err;
            drop(g);
            if failed < urls.len() {
                continue;
            }
            failed = 0;
            if !sleep_unless(&stop, t.pause) {
                return;
            }
        }
    })?;
    Ok(())
}

/// While a backup plays: the main stream is listened to every `every`, and `back` is set once it
/// has sound again.
fn probe_main(url: &str, ring: &SharedRing, stop: &AtomicBool, back: &AtomicBool, every: Duration) {
    while sleep_unless(stop, every) {
        if ring.lock().input == 0 || back.load(Ordering::Relaxed) {
            continue;
        }
        let heard = hear(url, stop);
        if stop.load(Ordering::Relaxed) {
            return;
        }
        ring.lock().note(0, Some(heard.clone().unwrap_or_else(|e| format!("failed: {}", shown(&e)))));
        if heard.as_deref() == Ok("has sound") {
            back.store(true, Ordering::Relaxed);
        }
    }
}

/// What PROBE_S seconds of `url` sound like: "has sound" when all of them but one have, the last
/// one too.
fn hear(url: &str, stop: &AtomicBool) -> Result<String, String> {
    let ring: SharedRing = Arc::default();
    let conn = Conn::new(stop, |l| (l.seconds >= PROBE_S).then_some(Why::Heard));
    let r = read_stream(url, &ring, &conn, 2 * RATE as usize * (PROBE_S as usize + 1));
    let l = *conn.levels.lock();
    if l.seconds < PROBE_S {
        return Err(r.err().unwrap_or_else(|| "too little audio".into()));
    }
    Ok(if l.loud_s + 1 >= PROBE_S && l.silent_s == 0 { "has sound" } else { "silent" }.into())
}

/// So far from the delay that is kept the sound jumps there at once (samples of both channels):
/// 300 ms, or a third of the delay when that is more.
const JUMP: usize = 2 * RATE as usize * 3 / 10;
/// How long the burst of a new connection takes to come in.
const BURST_IN: Duration = Duration::from_secs(1);
/// Within so much of the delay nothing is corrected: 15 ms.
const NEAR: f64 = (2 * RATE as usize * 15 / 1000) as f64;
/// The most frames a superframe is made longer or shorter by while the delay is being corrected:
/// half a percent, which is not heard as a change of pitch.
const MOST: usize = 29;

/// Frames of the kernel a sound is worked out with between its samples.
const TAPS: usize = 16;
/// Places between two samples the kernel is made for.
const PHASES: usize = 512;

/// The kernel (a sinc under a Hann window) for every place between two samples.
fn kernel() -> &'static [[f32; TAPS]] {
    static K: std::sync::OnceLock<Vec<[f32; TAPS]>> = std::sync::OnceLock::new();
    K.get_or_init(|| {
        let half = (TAPS / 2) as f64;
        (0..PHASES)
            .map(|p| {
                let f = p as f64 / PHASES as f64;
                let mut k = [0f64; TAPS];
                for (i, v) in k.iter_mut().enumerate() {
                    // the taps stand around the sample before the place, half of them on each side
                    let x = i as f64 - (half - 1.0) - f;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                    let window = if x.abs() >= half { 0.0 } else { 0.5 * (1.0 + (std::f64::consts::PI * x / half).cos()) };
                    *v = sinc * window;
                }
                let sum: f64 = k.iter().sum();
                k.map(|v| (v / sum) as f32)
            })
            .collect()
    })
}

/// A little more or less sound than is asked for, spread evenly over what is asked: played a
/// touch faster or slower, with nothing left out and nothing doubled. It keeps what it needs of
/// the sound before, so that one piece joins the next; the sound comes out half a kernel late.
struct Stretch {
    /// the last frames of what came (interleaved stereo)
    tail: Vec<f32>,
}

impl Stretch {
    fn new() -> Self {
        Self { tail: vec![0.0; 2 * TAPS] }
    }

    /// `chunk` (interleaved stereo) as `n` samples.
    fn fit(&mut self, chunk: &[f32], n: usize) -> Vec<f32> {
        let (have, want) = (chunk.len() / 2, n / 2);
        let mut buf = Vec::with_capacity(2 * TAPS + chunk.len());
        buf.extend_from_slice(&self.tail);
        buf.extend_from_slice(&chunk[..2 * have]);
        let from = TAPS - TAPS / 2;
        let mut out = Vec::with_capacity(n);
        if have == want {
            out.extend_from_slice(&buf[2 * from..2 * (from + want)]);
        } else if have == 0 {
            out.resize(n, 0.0);
        } else {
            let k = kernel();
            let step = have as f64 / want as f64;
            let last = buf.len() / 2 - 1;
            for i in 0..want {
                let pos = from as f64 + i as f64 * step;
                let base = pos as usize;
                let taps = &k[(((pos - base as f64) * PHASES as f64) as usize).min(PHASES - 1)];
                let first = base + 1 - TAPS / 2;
                let (mut l, mut r) = (0f32, 0f32);
                for (j, c) in taps.iter().enumerate() {
                    let f = (first + j).min(last);
                    l += c * buf[2 * f];
                    r += c * buf[2 * f + 1];
                }
                out.push(l);
                out.push(r);
            }
        }
        out.resize(n, 0.0);
        let total = buf.len();
        self.tail.clear();
        self.tail.extend_from_slice(&buf[total - 2 * TAPS..]);
        out
    }
}

/// Takes audio out of the ring at the playout clock, `delay_ms` behind the live edge. A stream
/// comes in lumps, so the delay is judged by the level of the ring on average: far above it (the
/// burst a server sends to a new listener, a stall made up for) the sound jumps to the delay at
/// once; anything less, and the difference of the clocks, is taken up by playing a touch faster
/// or slower (at most half a percent, the more the further off), which is not heard.
pub struct Playout {
    ring: SharedRing,
    pub delay_ms: u64,
    /// times the stream came too slowly and the sound stopped until the delay had filled again
    pub underruns: u64,
    /// times the sound jumped ahead to the delay
    pub skips: u64,
    /// the level of the ring when audio is taken, on average (samples)
    level: f64,
    stretch: Stretch,
    started: bool,
    /// frames faded in since the sound set in again
    faded: usize,
    last_title: Option<String>,
    /// one-second level and silence
    acc: (f64, u64, f32),
    acc_samples: u64,
    pub level_db: Option<f32>,
    pub peak_db: Option<f32>,
    pub silent_s: u32,
    pub silence_db: f32,
    r128: Option<ebur128::EbuR128>,
    /// EBU R128: momentary, short-term, integrated (LUFS), true peak (dBTP)
    pub lufs_m: Option<f32>,
    pub lufs_s: Option<f32>,
    pub lufs_i: Option<f32>,
    pub true_peak_db: Option<f32>,
    /// seconds the audio has looked like noise (most energy in sample-to-sample changes: hiss, a
    /// dead input with gain) instead of programme
    pub noise_s: u32,
    diff_acc: f64,
    prev: [f32; 2],
    /// slow loudness normalisation (a gain of 0 dB while it is off)
    pub auto: loudness::AutoLevel,
    /// the true peak of this second so far (linear), of the sound before the gain
    second_peak: f64,
    /// the gain put on the last sample, for a ramp to the next one
    applied: f32,
}

impl Playout {
    pub fn new(ring: SharedRing, delay_ms: u64) -> Self {
        Self {
            ring,
            delay_ms,
            underruns: 0,
            skips: 0,
            level: 0.0,
            stretch: Stretch::new(),
            started: false,
            faded: FADE,
            last_title: None,
            acc: (0.0, 0, 0.0),
            acc_samples: 0,
            level_db: None,
            peak_db: None,
            silent_s: 0,
            silence_db: -50.0,
            r128: ebur128::EbuR128::new(2, RATE, ebur128::Mode::M | ebur128::Mode::S | ebur128::Mode::I | ebur128::Mode::TRUE_PEAK).ok(),
            lufs_m: None,
            lufs_s: None,
            lufs_i: None,
            true_peak_db: None,
            noise_s: 0,
            diff_acc: 0.0,
            prev: [0.0; 2],
            auto: loudness::AutoLevel::new(),
            second_peak: 0.0,
            applied: 1.0,
        }
    }

    /// The normalisation's gain on `out`: from the gain put on the last sample to the gain of now,
    /// in a straight line over the block, so a change is never a step.
    fn put_gain(&mut self, out: &mut [f32]) {
        let (from, to) = (self.applied, self.auto.gain());
        if from == 1.0 && to == 1.0 {
            return;
        }
        let frames = (out.len() / 2).max(1) as f32;
        for (i, f) in out.chunks_exact_mut(2).enumerate() {
            let g = from + (to - from) * (i + 1) as f32 / frames;
            f[0] *= g;
            f[1] *= g;
        }
        self.applied = to;
    }

    /// `frames` stereo frames (2 * frames samples) as i16; silence while there is not enough audio.
    /// Also returns a new title when the audio of its change is played now.
    pub fn take(&mut self, frames: usize) -> (Vec<i16>, Option<String>) {
        let n = frames * 2;
        let mut g = self.ring.lock();
        // less than what is taken at once and half as much again cannot be kept
        let target = ((self.delay_ms * 2 * RATE as u64 / 1000) as usize).max(n + n / 2);
        let mut have = g.samples.len();
        if !self.started {
            if have < target {
                return (vec![0; n], None);
            }
            self.started = true;
            self.level = have as f64;
            self.stretch = Stretch::new();
            self.faded = 0;
        }
        if have < n {
            // underrun: what is left fades out, then silence until the delay has filled again
            self.started = false;
            self.underruns += 1;
            let left: Vec<f32> = g.samples.drain(..have & !1).collect();
            g.head += left.len() as u64;
            let mut out = self.stretch.fit(&left, left.len());
            let frames = out.len() / 2;
            for (i, f) in out.chunks_exact_mut(2).enumerate() {
                let w = ease(((frames - 1 - i) as f32 / FADE as f32).min(1.0));
                f[0] *= w;
                f[1] *= w;
            }
            out.resize(n, 0.0);
            drop(g);
            self.put_gain(&mut out);
            return (out.iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect(), None);
        }
        self.level += (have as f64 - self.level) / 50.0;
        // a second into a new stream its burst is in: the level is what the ring holds, so the
        // surplus goes in one jump, not in several as the average climbs
        if g.since.is_some_and(|t| t.elapsed() >= BURST_IN) {
            g.since = None;
            self.level = have as f64;
            // another stream, or the same one connected anew: its level is learnt anew
            self.auto.new_stream();
        }
        if self.level - target as f64 > JUMP.max(target / 3) as f64 {
            let skip = (((self.level - target as f64) as usize) & !1).min(have - n);
            // the sound before the jump and the sound after it cross over
            let before: Vec<f32> = g.samples.iter().take(2 * FADE).copied().collect();
            g.samples.drain(..skip);
            g.head += skip as u64;
            let m = before.len().min(g.samples.len()) / 2;
            for i in 0..2 * m {
                let w = ease((i / 2) as f32 / m as f32);
                g.samples[i] = before[i] * (1.0 - w) + g.samples[i] * w;
            }
            self.level -= skip as f64;
            self.skips += 1;
            have -= skip;
        }
        let over = self.level - target as f64;
        // frames more or less for this call: one for every 160 the level is off
        let shift = if over.abs() < NEAR { 0 } else { ((over.abs() / 320.0) as usize).clamp(1, MOST.min(frames / 8).max(1)) };
        let take = if over > 0.0 { n + 2 * shift } else { n - 2 * shift };
        let chunk: Vec<f32> = g.samples.drain(..take.min(have)).collect();
        g.head += chunk.len() as u64;
        let mut title = None;
        while g.titles.front().is_some_and(|(at, _)| *at <= g.head) {
            let (_, t) = g.titles.pop_front().unwrap();
            if self.last_title.as_ref() != Some(&t) {
                self.last_title = Some(t.clone());
                title = Some(t);
            }
        }
        drop(g);
        let mut out = self.stretch.fit(&chunk, n);
        // the sound sets in softly after a gap
        for f in out.chunks_exact_mut(2).take(FADE.saturating_sub(self.faded)) {
            let w = ease(self.faded as f32 / FADE as f32);
            f[0] *= w;
            f[1] *= w;
            self.faded += 1;
        }
        // levels
        for (i, &s) in out.iter().enumerate() {
            self.acc.0 += f64::from(s * s);
            self.acc.2 = self.acc.2.max(s.abs());
            let d = s - self.prev[i % 2];
            self.diff_acc += f64::from(d * d);
            self.prev[i % 2] = s;
        }
        self.acc.1 += out.len() as u64;
        self.acc_samples += frames as u64;
        if let Some(r) = self.r128.as_mut() {
            let _ = r.add_frames_f32(&out);
            let tp = (0..2).filter_map(|c| r.prev_true_peak(c).ok()).fold(0.0f64, f64::max);
            self.second_peak = self.second_peak.max(tp);
        }
        if self.acc_samples >= RATE as u64 {
            let rms = (self.acc.0 / self.acc.1.max(1) as f64).sqrt().max(1e-9);
            let db = (20.0 * rms.log10()) as f32;
            self.level_db = Some(db);
            self.peak_db = Some(20.0 * self.acc.2.max(1e-9).log10());
            self.silent_s = if db < self.silence_db { self.silent_s + 1 } else { 0 };
            // white noise: the differences carry about twice the energy of the signal; music far less
            let ratio = (self.diff_acc / self.acc.0.max(1e-12)).sqrt();
            self.noise_s = if db > -45.0 && ratio > 1.0 { self.noise_s + 1 } else { 0 };
            self.diff_acc = 0.0;
            if let Some(r) = &self.r128 {
                let f = |v: Result<f64, ebur128::Error>| v.ok().filter(|x| x.is_finite()).map(|x| x as f32);
                self.lufs_m = f(r.loudness_momentary());
                self.lufs_s = f(r.loudness_shortterm());
                self.lufs_i = f(r.loudness_global());
                let tp = (0..2).filter_map(|c| r.true_peak(c).ok()).fold(0.0f64, f64::max);
                self.true_peak_db = (tp > 0.0).then(|| (20.0 * tp.log10()) as f32);
                let second_peak = (self.second_peak > 0.0).then(|| (20.0 * self.second_peak.log10()) as f32);
                self.auto.second(self.lufs_s, second_peak);
            }
            self.second_peak = 0.0;
            self.acc = (0.0, 0, 0.0);
            self.acc_samples = 0;
        }
        // after the measurements: they are of the sound as it comes
        self.put_gain(&mut out);
        (out.iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect(), title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icy_title() {
        assert_eq!(parse_icy_title(b"StreamTitle='A - B';StreamUrl='';\0\0").as_deref(), Some("A - B"));
    }

    #[test]
    fn addresses_take_their_secrets_from_the_environment() {
        std::env::set_var("DABFORGE_TEST_BASE", "http://user:pass@stream.example.invalid:8000");
        assert_eq!(with_environment("${DABFORGE_TEST_BASE}/one").as_deref(), Ok("http://user:pass@stream.example.invalid:8000/one"));
        assert_eq!(with_environment("http://plain.example.invalid/x").as_deref(), Ok("http://plain.example.invalid/x"));
        assert_eq!(unset_variables("${DABFORGE_TEST_NOT_SET}/a${DABFORGE_TEST_BASE}"), ["DABFORGE_TEST_NOT_SET"]);
        assert!(with_environment("${DABFORGE_TEST_NOT_SET}/one").unwrap_err().contains("DABFORGE_TEST_NOT_SET"));
    }

    #[test]
    fn icy_blocks_are_taken_out_of_the_stream() {
        let ring: SharedRing = Arc::default();
        let mut meta = b"StreamTitle='A - B';".to_vec();
        meta.resize(32, 0);
        let mut stream = vec![1u8, 2, 3, 4, 2];
        stream.extend_from_slice(&meta);
        stream.extend_from_slice(&[5, 6, 7, 8, 0, 9]);
        let mut out = Vec::new();
        IcyReader { inner: &stream[..], metaint: 4, until_meta: 4, ring: ring.clone() }.read_to_end(&mut out).unwrap();
        assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(ring.lock().titles.front().map(|t| t.1.as_str()), Some("A - B"));
    }

    #[test]
    fn a_sync_word_alone_is_no_frame() {
        // MPEG-1 Layer III, 128 kbps, 44.1 kHz: 417 bytes, the next header right behind
        let mut two = vec![0u8; 417 + 4];
        two[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        two[417..].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        assert!(matches!(probe_mpeg(&two), Probe::Frame(417, 0)));
        assert!(matches!(probe_mpeg(&two[..300]), Probe::More));
        // the same sync word in data that goes on as something else
        two[417..].copy_from_slice(&[0x00, 0x12, 0xFF, 0xFF]);
        assert!(matches!(probe_mpeg(&two), Probe::No));
        // lossless audio near silence is full of 0xFFFF: no frame is found in it, no sound made
        let ring: SharedRing = Arc::default();
        let noise: Vec<u8> = (0..600_000u32).map(|i| if i % 7 < 2 { 0xFF } else { (i % 3) as u8 }).collect();
        let r = read_frames(&noise[..], Dec::Unknown, &mut Sink::new(&ring, 1 << 20), &AtomicBool::new(false));
        assert_eq!(r, Err("no MP3 or AAC frames in the stream".into()));
        assert_eq!(ring.lock().received_frames, 0);
    }

    #[test]
    fn playout_delays_and_reports_titles() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 100);
        assert_eq!(p.take(960).0, vec![0; 1920]); // not filled yet
        {
            let mut g = ring.lock();
            g.push(&vec![0.5; 2 * 4800], 1 << 22);
            g.title("Artist - Song".into());
            g.push(&vec![0.25; 2 * 4800], 1 << 22);
        }
        let (a, t) = p.take(4800);
        assert_eq!(a.len(), 9600);
        // behind the frames in which the sound sets in
        assert!(a[2 * FADE..4000].iter().all(|&s| (16382..=16384).contains(&s)), "{:?}", &a[100..110]);
        assert_eq!(t.as_deref(), Some("Artist - Song"));
    }

    #[test]
    fn the_burst_of_a_new_connection_is_left_out() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 300);
        // five seconds at once, as a server sends them to a new listener
        ring.lock().push(&vec![0.1; 2 * 5 * 48_000], 1 << 24);
        let _ = p.take(5760);
        // kept: 300 ms, less the superframe just taken
        assert_eq!(ring.lock().samples.len(), 2 * 48_000 * 3 / 10 - 2 * 5760);
        assert_eq!((p.skips, p.underruns), (1, 0));
        // real time from here on: the level stays
        for _ in 0..50 {
            ring.lock().push(&vec![0.1; 2 * 5760], 1 << 24);
            let _ = p.take(5760);
        }
        assert_eq!(ring.lock().samples.len(), 2 * 48_000 * 3 / 10 - 2 * 5760);
        assert_eq!(p.skips, 1);
        // and its level is measured: a steady 0.1 is 20 dB under full scale
        assert!(p.level_db.is_some_and(|l| (l + 20.0).abs() < 0.2), "{:?}", p.level_db);
    }

    #[test]
    fn a_touch_faster_or_slower_leaves_the_sound_whole() {
        for (hz, loss) in [(1_000.0f64, 0.005), (15_000.0, 0.06)] {
            for more in [5i64, -5, 29, -29, 0] {
                let mut st = Stretch::new();
                let (mut t, mut out) = (0u64, Vec::new());
                for _ in 0..20 {
                    let frames = (5760 + more) as usize;
                    let chunk: Vec<f32> = (0..frames)
                        .flat_map(|i| {
                            let v = (0.5 * (2.0 * std::f64::consts::PI * hz * (t + i as u64) as f64 / 48_000.0).sin()) as f32;
                            [v, v]
                        })
                        .collect();
                    t += frames as u64;
                    out.extend(st.fit(&chunk, 2 * 5760));
                }
                assert_eq!(out.len(), 20 * 2 * 5760);
                // past the start: as loud as it went in, and no step from one piece to the next
                let left: Vec<f32> = out[2 * 5760..].chunks(2).map(|f| f[0]).collect();
                let rms = (left.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / left.len() as f64).sqrt();
                assert!((rms / (0.5 / 2f64.sqrt()) - 1.0).abs() < loss, "{hz} Hz, {more}: {rms}");
                let steepest = 0.5 * 2.0 * std::f64::consts::PI * hz / 48_000.0 * (1.0 + more.abs() as f64 / 5760.0) * 1.1;
                let step = left.windows(2).map(|w| f64::from((w[1] - w[0]).abs())).fold(0.0, f64::max);
                assert!(step <= steepest.min(1.0), "{hz} Hz, {more}: a step of {step}");
            }
        }
    }

    /// The largest step from one sample of a channel to the next.
    fn steepest(s: &[f32]) -> f32 {
        s.windows(3).map(|w| (w[2] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn two_streams_meet_without_a_step() {
        let ring: SharedRing = Arc::default();
        Sink::new(&ring, 1 << 22).push(&vec![0.5; 2 * 4800], RATE, 2);
        // the next connection, another sound: the first fades out, the second in
        Sink::new(&ring, 1 << 22).push(&vec![-0.5; 2 * 4800], RATE, 2);
        let all: Vec<f32> = ring.lock().samples.iter().copied().collect();
        assert_eq!(all.len(), 4 * 4800);
        assert!(steepest(&all) < 0.01, "a step of {}", steepest(&all));
        assert_eq!((all[2 * 2400], all[2 * 7200]), (0.5, -0.5), "only the seam is touched");
    }

    #[test]
    fn a_jump_to_the_delay_crosses_over() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 300);
        {
            let mut g = ring.lock();
            g.push(&vec![0.3; 2 * 48_000], 1 << 24);
            g.push(&vec![-0.3; 2 * 4 * 48_000], 1 << 24);
        }
        let mut out = Vec::new();
        for _ in 0..4 {
            out.extend(p.take(5760).0.iter().map(|&s| f32::from(s) / 32767.0));
        }
        assert_eq!(p.skips, 1);
        assert!(steepest(&out[2 * FADE..]) < 0.01, "a step of {}", steepest(&out[2 * FADE..]));
    }

    #[test]
    fn the_burst_of_a_stream_that_takes_over_goes_in_one_jump() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 2750);
        Sink::new(&ring, 1 << 24).push(&vec![0.1; 2 * 3 * 48_000], RATE, 2);
        std::thread::sleep(BURST_IN);
        for _ in 0..40 {
            ring.lock().push(&vec![0.1; 2 * 5760], 1 << 24);
            let _ = p.take(5760);
        }
        assert_eq!(p.skips, 0);
        // another stream takes over, its server sends five seconds at once
        Sink::new(&ring, 1 << 24).push(&vec![0.2; 2 * 5 * 48_000], RATE, 2);
        for i in 0..80 {
            if i == 4 {
                std::thread::sleep(BURST_IN);
            }
            ring.lock().push(&vec![0.2; 2 * 5760], 1 << 24);
            let _ = p.take(5760);
        }
        assert_eq!(p.skips, 1);
        let kept = ring.lock().samples.len() as f64 / 2.0 / 48.0;
        assert!((kept - 2750.0).abs() < 150.0, "{kept} ms kept");
    }

    #[test]
    fn a_stream_that_runs_dry_fades_out_and_sets_in_again() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 200);
        ring.lock().push(&vec![0.4; 2 * 48_000 / 4], 1 << 24);
        let mut out = Vec::new();
        for _ in 0..4 {
            out.extend(p.take(5760).0.iter().map(|&s| f32::from(s) / 32767.0));
        }
        assert_eq!(p.underruns, 1);
        // sound again after the gap
        ring.lock().push(&vec![0.4; 2 * 48_000 / 2], 1 << 24);
        for _ in 0..2 {
            out.extend(p.take(5760).0.iter().map(|&s| f32::from(s) / 32767.0));
        }
        assert!(out.contains(&0.0) && out.last().is_some_and(|&s| s > 0.39));
        assert!(steepest(&out[2 * FADE..]) < 0.01, "a step of {}", steepest(&out[2 * FADE..]));
    }

    #[test]
    fn the_normalising_gain_comes_in_as_a_ramp_after_the_measurements() {
        let ring: SharedRing = Arc::default();
        let mut p = Playout::new(ring.clone(), 200);
        // the stream comes as fast as it is played, the delay held
        ring.lock().push(&vec![0.4; 2 * 9600], 1 << 24);
        let mut out = Vec::new();
        let mut round = |p: &mut Playout, out: &mut Vec<f32>| {
            ring.lock().push(&vec![0.4; 2 * 5760], 1 << 24);
            out.extend(p.take(5760).0.iter().map(|&s| f32::from(s) / 32767.0));
        };
        round(&mut p, &mut out);
        // the normalisation decides on 6 dB less
        p.auto.gain_db = -6.0;
        for _ in 0..3 {
            round(&mut p, &mut out);
        }
        let half = 0.4 * 10f32.powf(-6.0 / 20.0);
        assert!(out.last().is_some_and(|&s| (s - half).abs() < 0.002), "{:?}", out.last());
        // no step: over a block, as smooth as the fade in
        assert!(steepest(&out[2 * FADE..]) < 0.001, "a step of {}", steepest(&out[2 * FADE..]));
        // the meters still see the sound as it came
        assert!(p.peak_db.is_none() || p.peak_db.is_some_and(|d| d > -8.5), "{:?}", p.peak_db);
    }

    #[test]
    fn a_connection_gives_way_when_its_judge_says_so() {
        let ring: SharedRing = Arc::default();
        let stop = AtomicBool::new(false);
        let conn = Conn::new(&stop, |l| (l.silent_s >= 3).then_some(Why::Silent));
        let mut sink = Sink::watched(&ring, 1 << 24, &conn);
        for _ in 0..2 {
            sink.push(&vec![0.2; 2 * 48_000], RATE, 2);
        }
        sink.push(&vec![0.0; 2 * 48_000], RATE, 2);
        sink.push(&vec![0.001; 2 * 48_000], RATE, 2);
        assert!(!conn.leave.load(Ordering::Relaxed));
        sink.push(&vec![0.0; 2 * 48_000], RATE, 2);
        assert!(conn.leave.load(Ordering::Relaxed));
        assert_eq!(*conn.why.lock(), Some(Why::Silent));
        assert_eq!(*conn.levels.lock(), Levels { seconds: 5, silent_s: 3, loud_s: 2 });
    }

    /// A FLAC stream of `seconds` of `level` (stereo, 48 kHz, 16 bits) in frames of 0.1 s, as
    /// plain samples; `from` numbers its first frame.
    fn flac(level: f32, seconds: usize, from: u32, head: bool) -> Vec<u8> {
        fn crc8(b: &[u8]) -> u8 {
            b.iter().fold(0u8, |mut c, &x| {
                c ^= x;
                for _ in 0..8 {
                    c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
                }
                c
            })
        }
        fn crc16(b: &[u8]) -> u16 {
            b.iter().fold(0u16, |mut c, &x| {
                c ^= u16::from(x) << 8;
                for _ in 0..8 {
                    c = if c & 0x8000 != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
                }
                c
            })
        }
        const BLOCK: usize = 4800;
        let mut out = Vec::new();
        if head {
            out.extend(b"fLaC");
            out.extend([0x80, 0, 0, 34]);
            out.extend((BLOCK as u16).to_be_bytes());
            out.extend((BLOCK as u16).to_be_bytes());
            out.extend([0; 6]);
            out.extend(((48_000u64 << 44) | (1 << 41) | (15 << 36)).to_be_bytes());
            out.extend([0; 16]);
        }
        let v = ((level * 32767.0) as i16).to_be_bytes();
        for n in 0..seconds as u32 * 10 {
            // block size in 16 bits at the end, rate of the stream info; 2 channels, 16 bits
            let mut f = vec![0xFF, 0xF8, 0x70, 0x18];
            let mut num = [0u8; 4];
            f.extend(char::from_u32(from + n).unwrap().encode_utf8(&mut num).as_bytes());
            f.extend(((BLOCK - 1) as u16).to_be_bytes());
            f.push(crc8(&f));
            // each channel a subframe of plain samples
            let sub: Vec<u8> = std::iter::once(0x02).chain(std::iter::repeat_n(v, BLOCK).flatten()).collect();
            f.extend(&sub);
            f.extend(&sub);
            f.extend(crc16(&f).to_be_bytes());
            out.extend(f);
        }
        out
    }

    /// A stream server on this machine: every connection gets what `play` makes of its number,
    /// a piece every `every`, and is held open after the last one.
    fn server(play: impl Fn(usize) -> Vec<Vec<u8>> + Send + Sync + 'static, every: Duration, stop: Arc<AtomicBool>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/stream", l.local_addr().unwrap());
        let play = Arc::new(play);
        std::thread::spawn(move || {
            for (n, c) in l.incoming().enumerate() {
                let Ok(mut c) = c else { continue };
                let (play, stop) = (play.clone(), stop.clone());
                std::thread::spawn(move || {
                    use std::io::Write;
                    let mut req = [0u8; 1024];
                    let _ = c.read(&mut req);
                    let _ = c.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: audio/flac\r\n\r\n");
                    for piece in play(n) {
                        if stop.load(Ordering::Relaxed) || c.write_all(&piece).is_err() {
                            return;
                        }
                        std::thread::sleep(every);
                    }
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                });
            }
        });
        url
    }

    #[test]
    fn a_silent_main_stream_gives_way_to_the_backup_and_takes_over_again_with_sound() {
        let stop = Arc::new(AtomicBool::new(false));
        // the main stream: silent at the first connection, with sound from the next one on
        let main = server(|n| (0..200u32).map(|s| flac(if n == 0 { 0.0 } else { 0.25 }, 1, s * 10, s == 0)).collect(), Duration::from_millis(20), stop.clone());
        let backup = server(|_| (0..2000u32).map(|s| flac(0.5, 1, s * 10, s == 0)).collect(), Duration::from_millis(20), stop.clone());
        let ring: SharedRing = Arc::default();
        let t = Timing { silent_s: 3, probe_every: Duration::from_millis(500), pause: Duration::from_millis(100) };
        spawn_timed(vec![main, backup], ring.clone(), stop.clone(), 60_000, t).unwrap();
        let mut seen = Vec::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            let g = ring.lock();
            if seen.last() != Some(&g.input) {
                seen.push(g.input);
            }
            if seen == [0, 1, 0] && g.connected && g.inputs[0].note.is_none() {
                break;
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, Ordering::Relaxed);
        let g = ring.lock();
        assert_eq!(seen, [0, 1, 0], "{:?}", g.news);
        assert_eq!(g.news.len(), 2, "{:?}", g.news);
        assert!(g.news[0].starts_with("the main stream silent for 3 s, backup 1 takes over (http://127.0.0.1:"), "{}", g.news[0]);
        assert_eq!(g.news[1], "the main stream has sound again and takes over from backup 1");
        assert_eq!(g.backup_why, None);
        // the main stream plays, the backup was last heard playing
        assert_eq!(g.inputs.iter().map(|s| s.note.as_deref()).collect::<Vec<_>>(), [None, None]);
    }

    #[test]
    fn logins_are_left_out_of_what_is_shown() {
        assert_eq!(shown("http://user:secret@stream.example:8000/one"), "http://***@stream.example:8000/one");
        assert_eq!(shown("http://stream.example/one?mail=a@b.example"), "http://stream.example/one?mail=a@b.example");
        assert_eq!(shown("${BASE}/one"), "${BASE}/one");
    }
}
