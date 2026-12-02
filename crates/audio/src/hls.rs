//! HLS: a playlist (.m3u8) of short files of audio, taken as one stream. The segments are fetched
//! as the playlist names them, and their audio (ADTS AAC or MPEG audio: bare, in MPEG-TS or in
//! fragmented MP4) is handed on as one stream of frames at the pace of the clock, as a stream from
//! Icecast comes. Titles come from ID3 tags in the segments or from the playlist.
//!
//! Not a good input for DAB: it runs 10 to 30 s behind live, every segment is a lump of its own,
//! and one that comes late is a gap on air.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::SharedRing;

/// Whether the start of a response is a playlist, not audio.
pub(crate) fn is_playlist(ctype: &str, head: &[u8]) -> bool {
    head.starts_with(b"#EXT") || ctype.contains("mpegurl")
}

/// Segments before the end of a live playlist where listening starts: the HLS spec asks for no
/// fewer than three target durations.
const START_BEHIND: u64 = 3;
/// The most a playlist, an init section or a segment may weigh.
const MOST_BYTES: u64 = 64 << 20;
/// Segments fetched and not played yet: past that the fetching waits.
const QUEUE: usize = 8;
/// Failures in a row (of the playlist, or of segments) after which the stream counts as failed.
const FAILURES: u32 = 3;

/// The audio of one segment: frames, how long they last, a title they bring.
struct Segment {
    audio: Vec<u8>,
    seconds: f64,
    title: Option<String>,
}

/// An HLS stream as a stream of frames: the segments one after the other, each handed on in the
/// time it lasts. The first one comes at once, as the burst a server sends to a new listener.
pub(crate) struct Hls<'a> {
    rx: Receiver<Result<Segment, String>>,
    /// set: the fetching ends
    done: Arc<AtomicBool>,
    leave: &'a AtomicBool,
    stop: &'a AtomicBool,
    ring: SharedRing,
    audio: Vec<u8>,
    pos: usize,
    /// when the segment being handed on began, and how long it lasts
    from: Option<Instant>,
    lasts: Duration,
}

impl<'a> Hls<'a> {
    /// The stream of the playlist `text` that came from `url` (where the server put it, after any
    /// redirect). A master playlist: the stream of it with the best sound alone (see `pick`).
    pub(crate) fn open(agent: ureq::Agent, url: String, text: String, ring: SharedRing, leave: &'a AtomicBool, stop: &'a AtomicBool) -> Result<Self, String> {
        let (url, text) = if text.contains("#EXT-X-STREAM-INF") {
            let uri = pick(&text).ok_or("a master playlist without streams")?;
            let (body, at) = get(&agent, &resolve(&url, &uri), None).map_err(|e| format!("playlist: {e}"))?;
            (at, String::from_utf8_lossy(&body).into_owned())
        } else {
            (url, text)
        };
        if !text.contains("#EXT-X-TARGETDURATION") {
            return Err("a playlist, not HLS: give the address of the stream it names".into());
        }
        let (tx, rx) = sync_channel(QUEUE);
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        std::thread::Builder::new()
            .name("audio-hls".into())
            .spawn(move || {
                if let Err(e) = fetch(&agent, url, text, &tx, &d) {
                    let _ = tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { rx, done, leave, stop, ring, audio: Vec::new(), pos: 0, from: None, lasts: Duration::ZERO })
    }
}

impl Drop for Hls<'_> {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

impl Read for Hls<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.leave.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed) {
                return Ok(0);
            }
            if self.pos < self.audio.len() {
                // as much of the segment as its time so far
                let now = Instant::now();
                let part = match self.from {
                    Some(f) if !self.lasts.is_zero() => (now.saturating_duration_since(f).as_secs_f64() / self.lasts.as_secs_f64()).min(1.0),
                    _ => 1.0,
                };
                let may = (self.audio.len() as f64 * part).ceil() as usize;
                if may > self.pos {
                    let n = out.len().min(may - self.pos);
                    out[..n].copy_from_slice(&self.audio[self.pos..self.pos + n]);
                    self.pos += n;
                    return Ok(n);
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            match self.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Ok(seg)) => {
                    let now = Instant::now();
                    let lasts = Duration::from_secs_f64(seg.seconds.clamp(0.0, 600.0));
                    let behind = now.checked_sub(lasts).unwrap_or(now);
                    // where the one before ends, or at once when that is more than its own time
                    // ago (a segment that came late): no more than one segment in a lump
                    self.from = Some(match self.from {
                        Some(f) => (f + self.lasts).max(behind),
                        None => behind,
                    });
                    self.lasts = lasts;
                    if let Some(t) = seg.title {
                        self.ring.lock().title(t);
                    }
                    self.audio = seg.audio;
                    self.pos = 0;
                }
                Ok(Err(e)) => return Err(std::io::Error::other(e)),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
    }
}

/// The body at `url` (the part `range` = (from, length) of it) and where it came from in the end.
/// Errors name no address: one may carry a login or a token.
fn get(agent: &ureq::Agent, url: &str, range: Option<(u64, u64)>) -> Result<(Vec<u8>, String), String> {
    let mut req = agent.get(url);
    if let Some((from, len)) = range {
        req = req.set("Range", &format!("bytes={from}-{}", from + len.saturating_sub(1)));
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => t.kind().to_string(),
    })?;
    let partial = resp.status() == 206;
    let at = resp.get_url().to_string();
    let mut body = Vec::new();
    resp.into_reader().take(MOST_BYTES).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if let (Some((from, len)), false) = (range, partial) {
        // the whole file came: the part of it
        let from = from as usize;
        body = body.get(from..(from + len as usize).min(body.len())).ok_or_else(|| "a byte range past the end of its file".to_string())?.to_vec();
    }
    Ok((body, at))
}

/// `uri` of a playlist that came from `base`, as an address of its own.
fn resolve(base: &str, uri: &str) -> String {
    let uri = uri.trim();
    if uri.contains("://") {
        return uri.to_string();
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    if let Some(r) = uri.strip_prefix("//") {
        return format!("{scheme}://{r}");
    }
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let path = path.split(['?', '#']).next().unwrap_or("");
    let joined = if uri.starts_with('/') {
        uri.to_string()
    } else if uri.starts_with('?') {
        format!("{path}{uri}")
    } else {
        format!("{}{uri}", &path[..path.rfind('/').map_or(0, |i| i + 1)])
    };
    let (p, query) = joined.split_at(joined.find(['?', '#']).unwrap_or(joined.len()));
    let parts: Vec<&str> = p.split('/').collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, s) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        match *s {
            "." => {}
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
            }
            _ => {
                out.push(s);
                continue;
            }
        }
        if last {
            out.push("");
        }
    }
    let p = out.join("/");
    let p = if p.starts_with('/') { p } else { format!("/{p}") };
    format!("{scheme}://{host}{p}{query}")
}

/// The attributes of a tag: KEY=value or KEY="value", by commas.
fn attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while let Some((k, after)) = rest.split_once('=') {
        let (v, tail) = match after.strip_prefix('"') {
            Some(q) => q.split_once('"').unwrap_or((q, "")),
            None => after.split_once(',').unwrap_or((after, "")),
        };
        out.push((k.trim().to_ascii_uppercase(), v.to_string()));
        rest = tail.trim_start().trim_start_matches(',').trim_start();
    }
    out
}

fn attr(a: &[(String, String)], key: &str) -> Option<String> {
    a.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// The media playlist to follow of a master playlist: the stream of sound alone with the most
/// bits; else the sound of the stream with the most bits, when its sound is a playlist of its
/// own; else the stream with the fewest bits (its pictures are fetched and left out).
fn pick(text: &str) -> Option<String> {
    struct Variant {
        bandwidth: u64,
        pictures: bool,
        audio: Option<String>,
        uri: String,
    }
    let mut variants: Vec<Variant> = Vec::new();
    // group, default, uri
    let mut sound: Vec<(String, bool, String)> = Vec::new();
    let mut pending: Option<Vec<(String, String)>> = None;
    for line in text.lines().map(str::trim) {
        if let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(attrs(a));
        } else if let Some(a) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = attrs(a);
            if let (Some("AUDIO"), Some(group), Some(uri)) = (attr(&a, "TYPE").as_deref(), attr(&a, "GROUP-ID"), attr(&a, "URI")) {
                sound.push((group, attr(&a, "DEFAULT").as_deref() == Some("YES"), uri));
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some(a) = pending.take() {
                let codecs = attr(&a, "CODECS").unwrap_or_default().to_ascii_lowercase();
                let pictures = attr(&a, "RESOLUTION").is_some() || ["avc", "hvc", "hev", "av01", "vp09", "vp8", "mp4v", "dvh"].iter().any(|v| codecs.contains(v));
                variants.push(Variant { bandwidth: attr(&a, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0), pictures, audio: attr(&a, "AUDIO"), uri: line.to_string() });
            }
        }
    }
    if let Some(v) = variants.iter().filter(|v| !v.pictures).max_by_key(|v| v.bandwidth) {
        return Some(v.uri.clone());
    }
    let own = |v: &&Variant| v.audio.as_ref().is_some_and(|g| sound.iter().any(|s| &s.0 == g));
    if let Some(v) = variants.iter().filter(own).max_by_key(|v| v.bandwidth) {
        let group: Vec<&(String, bool, String)> = sound.iter().filter(|s| Some(&s.0) == v.audio.as_ref()).collect();
        return group.iter().find(|s| s.1).or(group.first()).map(|s| s.2.clone());
    }
    variants.iter().min_by_key(|v| v.bandwidth).map(|v| v.uri.clone())
}

/// Where a file of a playlist is: its address, and the part of it (from, length) when not all.
type Place = (String, Option<(u64, u64)>);

/// A segment as a media playlist names it.
#[derive(Debug, Clone, PartialEq)]
struct Seg {
    uri: String,
    seconds: f64,
    /// (from, length) in its file
    range: Option<(u64, u64)>,
    /// the init section (fragmented MP4)
    map: Option<Place>,
    /// the method of encryption, when there is one
    encrypted: Option<String>,
    title: Option<String>,
}

#[derive(Debug, Default)]
struct Media {
    target: f64,
    /// the media sequence number of the first segment
    first: u64,
    segs: Vec<Seg>,
    ended: bool,
}

/// "length[@from]" of a byte range.
fn byterange(v: &str) -> Option<(u64, Option<u64>)> {
    let (len, from) = match v.trim().split_once('@') {
        Some((n, f)) => (n, Some(f.trim().parse().ok()?)),
        None => (v.trim(), None),
    };
    Some((len.trim().parse().ok()?, from))
}

/// A title in what follows the duration of #EXTINF, as some radio streams have it:
/// title="...",artist="...".
fn extinf_title(rest: &str) -> Option<String> {
    if !rest.contains('=') {
        return None;
    }
    let a = attrs(rest);
    crate::ogg::title_of(attr(&a, "ARTIST").as_deref(), attr(&a, "TITLE").as_deref())
}

/// A media playlist that came from `base`.
fn parse_media(text: &str, base: &str) -> Media {
    let mut m = Media { target: 6.0, ..Default::default() };
    let (mut seconds, mut title, mut range, mut map, mut key) = (0.0, None, None, None, None);
    // where the last byte range of a file ended: a range without its start begins there
    let mut ends: HashMap<String, u64> = HashMap::new();
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            m.target = v.trim().parse().unwrap_or(6.0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            m.first = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let (d, rest) = v.split_once(',').unwrap_or((v, ""));
            seconds = d.trim().parse().unwrap_or(0.0);
            title = extinf_title(rest);
        } else if let Some(v) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = byterange(v);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let a = attrs(v);
            map = attr(&a, "URI").map(|u| (resolve(base, &u), attr(&a, "BYTERANGE").and_then(|r| byterange(&r)).map(|(len, from)| (from.unwrap_or(0), len))));
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            key = attr(&attrs(v), "METHOD").filter(|m| m != "NONE");
        } else if line == "#EXT-X-ENDLIST" {
            m.ended = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let uri = resolve(base, line);
            let range = range.take().map(|(len, from): (u64, Option<u64>)| {
                let from = from.unwrap_or_else(|| ends.get(&uri).copied().unwrap_or(0));
                ends.insert(uri.clone(), from + len);
                (from, len)
            });
            m.segs.push(Seg { uri, seconds, range, map: map.clone(), encrypted: key.clone(), title: title.take() });
            seconds = 0.0;
        }
    }
    m
}

/// Fetches the segments of the media playlist `text` (from `url`) as they come and hands their
/// audio to `tx`, until `done`, the end of a playlist that ends, or an error.
fn fetch(agent: &ureq::Agent, mut url: String, mut text: String, tx: &SyncSender<Result<Segment, String>>, done: &AtomicBool) -> Result<(), String> {
    let mut next: Option<u64> = None;
    // the init section in use: where it is, what it says
    let mut init: Option<(Place, Mp4Init)> = None;
    let mut ts = Ts::default();
    let mut failures = 0u32;
    let mut loaded = Instant::now();
    loop {
        let m = parse_media(&text, &url);
        let end = m.first + m.segs.len() as u64;
        let from = match next {
            Some(n) if (m.first..=end).contains(&n) => n,
            // a playlist that ends is played from its start; a live one a few segments before
            // its end, also when it has moved on past what was played (or started anew)
            None if m.ended => m.first,
            _ => end.saturating_sub(START_BEHIND).max(m.first),
        };
        let mut got = false;
        for (seq, seg) in (m.first..).zip(&m.segs).skip((from - m.first) as usize) {
            if done.load(Ordering::Relaxed) {
                return Ok(());
            }
            if let Some(method) = &seg.encrypted {
                return Err(format!("encrypted HLS ({method}) is not read"));
            }
            if let Some(map) = &seg.map {
                if init.as_ref().is_none_or(|(at, _)| at != map) {
                    let (b, _) = get(agent, &map.0, map.1).map_err(|e| format!("init section: {e}"))?;
                    init = Some((map.clone(), parse_init(&b)?));
                }
            }
            next = Some(seq + 1);
            got = true;
            match get(agent, &seg.uri, seg.range).or_else(|_| get(agent, &seg.uri, seg.range)) {
                Ok((b, _)) => {
                    failures = 0;
                    let (audio, title) = segment_audio(&b, init.as_ref().map(|i| &i.1), &mut ts)?;
                    let s = Segment { audio, seconds: seg.seconds, title: title.or_else(|| seg.title.clone()) };
                    if tx.send(Ok(s)).is_err() {
                        return Ok(());
                    }
                }
                // a segment that does not come is left out: a gap; several in a row, a failure
                Err(e) => {
                    failures += 1;
                    if failures >= FAILURES {
                        return Err(format!("segments: {e}"));
                    }
                }
            }
        }
        if m.ended && next.is_some_and(|n| n >= end) {
            return Ok(());
        }
        // a live playlist is loaded again its target duration after the last time when it
        // brought something new, half that when it did not
        let wait = Duration::from_secs_f64(if got { m.target } else { m.target / 2.0 }.clamp(0.5, 30.0));
        if !crate::sleep_unless(done, (loaded + wait).saturating_duration_since(Instant::now())) {
            return Ok(());
        }
        loop {
            loaded = Instant::now();
            match get(agent, &url, None) {
                Ok((b, at)) => {
                    text = String::from_utf8_lossy(&b).into_owned();
                    url = at;
                    failures = 0;
                    break;
                }
                Err(e) => {
                    failures += 1;
                    if failures >= FAILURES {
                        return Err(format!("playlist: {e}"));
                    }
                    if !crate::sleep_unless(done, Duration::from_secs(1)) {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// The audio of one segment as frames (ADTS or MPEG audio), and a title it brings.
fn segment_audio(data: &[u8], init: Option<&Mp4Init>, ts: &mut Ts) -> Result<(Vec<u8>, Option<String>), String> {
    let mut out = Vec::new();
    let mut title = None;
    if data.first() == Some(&0x47) && data.get(188).is_none_or(|&b| b == 0x47) {
        ts_audio(data, ts, &mut out, &mut title)?;
    } else if is_mp4(data) {
        let init = init.ok_or("a segment of fragmented MP4 without its init section")?;
        mp4_audio(data, init, &mut out)?;
    } else {
        // packed audio: frames, maybe an ID3 tag before them
        let skip = id3_len(data).unwrap_or(0);
        if skip > 0 {
            title = id3_title(data);
        }
        out.extend_from_slice(data.get(skip..).unwrap_or_default());
    }
    Ok((out, title))
}

// ---- MPEG-TS

/// What the tables of a transport stream said: where the programme map is, where its sound and
/// its timed metadata (ID3) are.
#[derive(Debug, Default)]
struct Ts {
    pmt: Option<u16>,
    audio: Option<u16>,
    meta: Option<u16>,
    /// the stream type of sound that is not read, when that is all there is
    other: Option<u8>,
}

/// The section of a table in a payload that starts one: past its pointer field.
fn section(payload: &[u8]) -> Option<&[u8]> {
    let pointer = *payload.first()? as usize;
    let t = payload.get(1 + pointer..)?;
    let len = ((usize::from(t.get(1)? & 0x0F)) << 8) | usize::from(*t.get(2)?);
    // the CRC at the end is left out
    t.get(..(3 + len).saturating_sub(4).min(t.len()))
}

fn pid_at(b: &[u8], i: usize) -> Option<u16> {
    Some((u16::from(b.get(i)? & 0x1F) << 8) | u16::from(*b.get(i + 1)?))
}

/// The body of a PES packet that starts in `payload`.
fn pes_body(payload: &[u8]) -> &[u8] {
    if payload.starts_with(&[0, 0, 1]) && payload.len() >= 9 {
        payload.get(9 + payload[8] as usize..).unwrap_or_default()
    } else {
        payload
    }
}

/// The sound (MPEG audio or ADTS AAC) of a transport stream, the title in its timed metadata.
fn ts_audio(data: &[u8], ts: &mut Ts, out: &mut Vec<u8>, title: &mut Option<String>) -> Result<(), String> {
    fn take_meta(meta: &mut Vec<u8>, title: &mut Option<String>) {
        if let Some(t) = id3_title(meta) {
            *title = Some(t);
        }
        meta.clear();
    }
    let mut meta: Vec<u8> = Vec::new();
    for p in data.chunks_exact(188) {
        if p[0] != 0x47 {
            continue;
        }
        let pid = (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]);
        let start = p[1] & 0x40 != 0;
        let afc = (p[3] >> 4) & 3;
        if afc & 1 == 0 {
            continue;
        }
        let at = if afc & 2 != 0 { 5 + p[4] as usize } else { 4 };
        let Some(payload) = p.get(at..) else { continue };
        if pid == 0 && start {
            // the first programme
            if let Some(t) = section(payload).filter(|t| t[0] == 0) {
                ts.pmt = (8..t.len().saturating_sub(3)).step_by(4).find(|&i| t[i] != 0 || t[i + 1] != 0).and_then(|i| pid_at(t, i + 2)).or(ts.pmt);
            }
        } else if Some(pid) == ts.pmt && start {
            if let Some(t) = section(payload).filter(|t| t[0] == 2 && t.len() >= 12) {
                let mut i = 12 + (((usize::from(t[10] & 0x0F)) << 8) | usize::from(t[11]));
                let (mut audio, mut meta_pid, mut other) = (None, None, None);
                while i + 5 <= t.len() {
                    let (kind, pid) = (t[i], pid_at(t, i + 1));
                    match kind {
                        0x03 | 0x04 | 0x0F if audio.is_none() => audio = pid,
                        0x15 => meta_pid = pid,
                        0x11 | 0x81 | 0x87 => other = Some(kind),
                        _ => {}
                    }
                    i += 5 + (((usize::from(t[i + 3] & 0x0F)) << 8) | usize::from(t[i + 4]));
                }
                (ts.audio, ts.meta, ts.other) = (audio.or(ts.audio), meta_pid.or(ts.meta), other);
            }
        } else if Some(pid) == ts.audio {
            out.extend_from_slice(if start { pes_body(payload) } else { payload });
        } else if Some(pid) == ts.meta {
            if start {
                take_meta(&mut meta, title);
                meta.extend_from_slice(pes_body(payload));
            } else {
                meta.extend_from_slice(payload);
            }
        }
    }
    take_meta(&mut meta, title);
    if ts.audio.is_none() {
        return Err(match ts.other {
            Some(k) => format!("an MPEG-TS segment with sound of the stream type 0x{k:02X}: MP3 and AAC are read"),
            None => "an MPEG-TS segment without sound in it".into(),
        });
    }
    Ok(())
}

// ---- ID3

/// Length of the ID3v2 tag at the start of `b`: header, frames, footer.
fn id3_len(b: &[u8]) -> Option<usize> {
    if b.len() < 10 || &b[..3] != b"ID3" {
        return None;
    }
    let size = b[6..10].iter().fold(0usize, |a, &c| (a << 7) | usize::from(c & 0x7F));
    Some(10 + size + if b[5] & 0x10 != 0 { 10 } else { 0 })
}

fn syncsafe(n: u32) -> usize {
    ((n & 0x7F) | (((n >> 8) & 0x7F) << 7) | (((n >> 16) & 0x7F) << 14) | (((n >> 24) & 0x7F) << 21)) as usize
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some((u64::from(be32(b, at)?) << 32) | u64::from(be32(b, at + 4)?))
}

/// "artist - title" of an ID3v2.3/2.4 tag (TPE1, TIT2).
fn id3_title(b: &[u8]) -> Option<String> {
    let end = id3_len(b)?.min(b.len());
    let version = b[3];
    if version < 3 {
        return None;
    }
    let mut i = 10;
    if b[5] & 0x40 != 0 {
        let n = be32(b, 10)?;
        i += if version == 4 { syncsafe(n) } else { 4 + n as usize };
    }
    let (mut artist, mut title) = (None, None);
    while i + 10 <= end && b[i] != 0 {
        let raw = be32(b, i + 4)?;
        let size = if version == 4 { syncsafe(raw) } else { raw as usize };
        let body = b.get(i + 10..(i + 10 + size).min(end))?;
        match &b[i..i + 4] {
            b"TIT2" => title = id3_text(body),
            b"TPE1" => artist = id3_text(body),
            _ => {}
        }
        i += 10 + size;
    }
    crate::ogg::title_of(artist.as_deref(), title.as_deref())
}

/// The first string of a text frame of ID3.
fn id3_text(b: &[u8]) -> Option<String> {
    let (&encoding, t) = b.split_first()?;
    let s = match encoding {
        0 => t.iter().map(|&c| char::from(c)).collect::<String>(),
        3 => String::from_utf8_lossy(t).into_owned(),
        1 | 2 => {
            let (big, t) = match t {
                [0xFE, 0xFF, rest @ ..] => (true, rest),
                [0xFF, 0xFE, rest @ ..] => (false, rest),
                _ => (encoding == 2, t),
            };
            let units: Vec<u16> = t.chunks_exact(2).map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let s = s.split('\0').next().unwrap_or("").trim().to_string();
    (!s.is_empty()).then_some(s)
}

// ---- fragmented MP4

/// What the init section of fragmented MP4 says of its sound.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mp4Init {
    track: u32,
    sound: Mp4Sound,
    /// the size of a sample when a fragment does not give one
    default_size: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mp4Sound {
    /// the fields of an ADTS header: profile (object type - 1), sampling frequency index, channels
    Aac(u8, u8, u8),
    Mpeg,
}

fn is_mp4(b: &[u8]) -> bool {
    b.get(4..8).is_some_and(|k| [b"ftyp", b"styp", b"moof", b"sidx", b"emsg", b"prft", b"moov"].iter().any(|x| k == *x))
}

/// The boxes of MP4 at one level: (type, body, where the box starts in `b`).
fn boxes(b: &[u8]) -> Vec<([u8; 4], &[u8], usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 8 <= b.len() {
        let size = u64::from(be32(b, i).unwrap_or(0));
        let kind = [b[i + 4], b[i + 5], b[i + 6], b[i + 7]];
        let (head, size) = match size {
            0 => (8, (b.len() - i) as u64),
            1 => match be64(b, i + 8) {
                Some(s) => (16, s),
                None => break,
            },
            s => (8, s),
        };
        if size < head as u64 || i as u64 + size > b.len() as u64 {
            break;
        }
        out.push((kind, &b[i + head..i + size as usize], i));
        i += size as usize;
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, ..)| k == kind).map(|(_, body, _)| body)
}

/// Bits of a byte string, first bit first.
struct Bits<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.b.get(self.at / 8)?;
            v = (v << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Some(v)
    }

    fn object_type(&mut self) -> Option<u32> {
        match self.take(5)? {
            31 => Some(32 + self.take(6)?),
            t => Some(t),
        }
    }
}

/// The fields of an ADTS header for an AudioSpecificConfig: of the AAC core under SBR and PS
/// (a decoder finds those in the frames).
fn asc_adts(asc: &[u8]) -> Option<(u8, u8, u8)> {
    let mut bits = Bits { b: asc, at: 0 };
    let mut aot = bits.object_type()?;
    let sfi = bits.take(4)?;
    if sfi == 15 {
        return None;
    }
    let channels = bits.take(4)?;
    if aot == 5 || aot == 29 {
        if bits.take(4)? == 15 {
            bits.take(24)?;
        }
        aot = bits.object_type()?;
    }
    (1..=4).contains(&aot).then_some(((aot - 1) as u8, sfi as u8, channels as u8))
}

fn adts_header((profile, sfi, channels): (u8, u8, u8), payload: usize) -> [u8; 7] {
    let len = payload + 7;
    [0xFF, 0xF1, (profile << 6) | (sfi << 2) | (channels >> 2), ((channels & 3) << 6) | ((len >> 11) as u8 & 3), (len >> 3) as u8, (((len & 7) as u8) << 5) | 0x1F, 0xFC]
}

/// The sound of an esds box (past its version and flags).
fn esds_sound(b: &[u8]) -> Result<Mp4Sound, String> {
    let bad = || "an esds box that cannot be read".to_string();
    // a descriptor: its tag, where its body starts, its length (in up to four bytes of seven bits)
    let desc = |at: usize| -> Option<(u8, usize, usize)> {
        let tag = *b.get(at)?;
        let (mut len, mut i) = (0usize, at + 1);
        for _ in 0..4 {
            let c = *b.get(i)?;
            i += 1;
            len = (len << 7) | usize::from(c & 0x7F);
            if c & 0x80 == 0 {
                break;
            }
        }
        Some((tag, i, len))
    };
    let (tag, mut i, _) = desc(0).ok_or_else(bad)?;
    if tag != 3 {
        return Err(bad());
    }
    let flags = *b.get(i + 2).ok_or_else(bad)?;
    i += 3;
    if flags & 0x80 != 0 {
        i += 2;
    }
    if flags & 0x40 != 0 {
        i += 1 + usize::from(*b.get(i).ok_or_else(bad)?);
    }
    if flags & 0x20 != 0 {
        i += 2;
    }
    let (tag, j, _) = desc(i).ok_or_else(bad)?;
    if tag != 4 {
        return Err(bad());
    }
    let oti = *b.get(j).ok_or_else(bad)?;
    match oti {
        0x69 | 0x6B => return Ok(Mp4Sound::Mpeg),
        0x40 | 0x66..=0x68 => {}
        _ => return Err(format!("fragmented MP4 with sound of the kind 0x{oti:02X}: MP3 and AAC are read")),
    }
    let (tag, k, len) = desc(j + 13).ok_or_else(bad)?;
    let asc = b.get(k..k + len).filter(|_| tag == 5).ok_or_else(bad)?;
    asc_adts(asc).map(|(p, s, c)| Mp4Sound::Aac(p, s, c)).ok_or_else(|| "an AAC configuration that ADTS cannot carry".to_string())
}

/// The track of sound in an init section, and what it is.
fn parse_init(b: &[u8]) -> Result<Mp4Init, String> {
    let moov = child(b, b"moov").ok_or("an init section without moov")?;
    for (kind, trak, _) in boxes(moov) {
        let Some(mdia) = child(trak, b"mdia").filter(|_| &kind == b"trak") else { continue };
        if child(mdia, b"hdlr").and_then(|h| h.get(8..12)) != Some(&b"soun"[..]) {
            continue;
        }
        let tkhd = child(trak, b"tkhd").ok_or("a track without tkhd")?;
        let track = if tkhd.first() == Some(&1) { be32(tkhd, 20) } else { be32(tkhd, 12) }.ok_or("a track without tkhd")?;
        let stsd = child(mdia, b"minf").and_then(|m| child(m, b"stbl")).and_then(|s| child(s, b"stsd")).ok_or("a track without stsd")?;
        let (entry, body, _) = *boxes(stsd.get(8..).unwrap_or_default()).first().ok_or("a track without a sample entry")?;
        let sound = match &entry {
            b"mp4a" => {
                // past the audio sample entry, longer in its versions 1 and 2
                let skip = 28
                    + match body.get(8..10) {
                        Some([0, 1]) => 16,
                        Some([0, 2]) => 36,
                        _ => 0,
                    };
                let esds = child(body.get(skip..).unwrap_or_default(), b"esds").ok_or("mp4a without esds")?;
                esds_sound(esds.get(4..).unwrap_or_default())?
            }
            b".mp3" => Mp4Sound::Mpeg,
            other => return Err(format!("fragmented MP4 with {} sound: MP3 and AAC are read", String::from_utf8_lossy(other).trim())),
        };
        let default_size = child(moov, b"mvex").and_then(|mv| boxes(mv).into_iter().find(|(k, t, _)| k == b"trex" && be32(t, 4) == Some(track))).and_then(|(_, t, _)| be32(t, 16)).unwrap_or(0);
        return Ok(Mp4Init { track, sound, default_size });
    }
    Err("an init section without sound".into())
}

/// The samples of the sound track in a segment of fragmented MP4, as frames.
fn mp4_audio(data: &[u8], init: &Mp4Init, out: &mut Vec<u8>) -> Result<(), String> {
    let short = || "a segment of fragmented MP4 shorter than its samples".to_string();
    for (kind, moof, moof_at) in boxes(data) {
        if &kind != b"moof" {
            continue;
        }
        for (kind, traf, _) in boxes(moof) {
            let Some(tfhd) = child(traf, b"tfhd").filter(|_| &kind == b"traf") else { continue };
            if be32(tfhd, 4) != Some(init.track) {
                continue;
            }
            let flags = be32(tfhd, 0).unwrap_or(0);
            let mut i = 8;
            // offsets count from the start of the moof box unless the fragment gives a base
            let base = if flags & 1 != 0 {
                i += 8;
                be64(tfhd, 8).ok_or_else(short)? as usize
            } else {
                moof_at
            };
            i += 4 * (usize::from(flags & 2 != 0) + usize::from(flags & 8 != 0));
            let size = if flags & 0x10 != 0 { be32(tfhd, i).ok_or_else(short)? } else { init.default_size };
            let mut pos = base;
            for (kind, trun, _) in boxes(traf) {
                if &kind != b"trun" {
                    continue;
                }
                let f = be32(trun, 0).unwrap_or(0);
                let count = be32(trun, 4).unwrap_or(0);
                let mut j = 8;
                if f & 1 != 0 {
                    pos = (base as i64 + i64::from(be32(trun, j).ok_or_else(short)? as i32)) as usize;
                    j += 4;
                }
                if f & 4 != 0 {
                    j += 4;
                }
                for _ in 0..count {
                    if f & 0x100 != 0 {
                        j += 4;
                    }
                    let s = if f & 0x200 != 0 {
                        j += 4;
                        be32(trun, j - 4).ok_or_else(short)?
                    } else {
                        size
                    } as usize;
                    j += 4 * (usize::from(f & 0x400 != 0) + usize::from(f & 0x800 != 0));
                    if s == 0 {
                        return Err("fragmented MP4 with samples of no size".into());
                    }
                    let sample = data.get(pos..pos + s).ok_or_else(short)?;
                    match init.sound {
                        Mp4Sound::Aac(p, sfi, c) if s + 7 < 1 << 13 => {
                            out.extend_from_slice(&adts_header((p, sfi, c), s));
                            out.extend_from_slice(sample);
                        }
                        Mp4Sound::Aac(..) => {}
                        Mp4Sound::Mpeg => out.extend_from_slice(sample),
                    }
                    pos += s;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames;
    use parking_lot::Mutex;
    use std::io::Write;

    #[test]
    fn addresses_in_a_playlist() {
        let base = "https://cdn.example/live/radio/index.m3u8?token=1";
        assert_eq!(resolve(base, "seg1.ts"), "https://cdn.example/live/radio/seg1.ts");
        assert_eq!(resolve(base, "../other/seg1.ts?x=2"), "https://cdn.example/live/other/seg1.ts?x=2");
        assert_eq!(resolve(base, "/abs/seg.aac"), "https://cdn.example/abs/seg.aac");
        assert_eq!(resolve(base, "//other.example/s.ts"), "https://other.example/s.ts");
        assert_eq!(resolve(base, "http://x.example/a.ts"), "http://x.example/a.ts");
        assert_eq!(resolve("http://h.example:8000", "a.ts"), "http://h.example:8000/a.ts");
    }

    #[test]
    fn a_master_playlist_gives_its_best_sound() {
        let audio_only = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.5\"\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS=\"mp4a.40.2\"\nhigh.m3u8\n";
        assert_eq!(pick(audio_only).as_deref(), Some("high.m3u8"));
        let own_audio = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a1\",NAME=\"x\",DEFAULT=NO,URI=\"a1-other.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a1\",NAME=\"y\",DEFAULT=YES,URI=\"a1.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a0\",DEFAULT=YES,URI=\"a0.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=500000,RESOLUTION=640x360,AUDIO=\"a0\"\nv0.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f,mp4a.40.2\",AUDIO=\"a1\"\nv1.m3u8\n";
        assert_eq!(pick(own_audio).as_deref(), Some("a1.m3u8"));
        let muxed = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,CODECS=\"avc1.4d401f,mp4a.40.2\"\nhd.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=400000,CODECS=\"avc1.42e00a,mp4a.40.2\"\nsd.m3u8\n";
        assert_eq!(pick(muxed).as_deref(), Some("sd.m3u8"));
    }

    #[test]
    fn a_media_playlist() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:41\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"700@0\"\n#EXTINF:9.98,title=\"A Song\",artist=\"A Band\"\nseg41.m4s\n#EXT-X-BYTERANGE:1000@700\n#EXTINF:10.0,\nall.m4s\n#EXT-X-BYTERANGE:500\n#EXTINF:5,\nall.m4s\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:10,\nseg44.m4s\n#EXT-X-ENDLIST\n";
        let m = parse_media(text, "http://h.example/r/list.m3u8");
        assert_eq!((m.target, m.first, m.ended, m.segs.len()), (10.0, 41, true, 4));
        assert_eq!(m.segs[0].uri, "http://h.example/r/seg41.m4s");
        assert_eq!(m.segs[0].title.as_deref(), Some("A Band - A Song"));
        assert_eq!(m.segs[0].map, Some(("http://h.example/r/init.mp4".into(), Some((0, 700)))));
        assert_eq!((m.segs[1].range, m.segs[2].range), (Some((700, 1000)), Some((1700, 500))));
        assert_eq!((m.segs[1].seconds, m.segs[1].title.clone()), (10.0, None));
        assert_eq!((m.segs[2].encrypted.clone(), m.segs[3].encrypted.as_deref()), (None, Some("AES-128")));
    }

    fn id3(artist: &str, title: &str) -> Vec<u8> {
        let mut frames = Vec::new();
        for (id, text) in [(b"TPE1", artist), (b"TIT2", title)] {
            let mut body = vec![3u8];
            body.extend_from_slice(text.as_bytes());
            frames.extend_from_slice(id);
            frames.extend_from_slice(&(body.len() as u32).to_be_bytes());
            frames.extend_from_slice(&[0, 0]);
            frames.extend_from_slice(&body);
        }
        let n = frames.len() as u32;
        let mut out = b"ID3\x04\x00\x00".to_vec();
        out.extend_from_slice(&[(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
        out.extend_from_slice(&frames);
        out
    }

    fn ts_packet(pid: u16, start: bool, cc: u8, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, if start { 0x40 } else { 0 } | (pid >> 8) as u8, pid as u8];
        if payload.len() >= 184 {
            p.push(0x10 | (cc & 15));
            p.extend_from_slice(&payload[..184]);
        } else {
            p.push(0x30 | (cc & 15));
            let af = 183 - payload.len();
            p.push(af as u8);
            if af > 0 {
                p.push(0);
                p.extend(std::iter::repeat_n(0xFF, af - 1));
            }
            p.extend_from_slice(payload);
        }
        assert_eq!(p.len(), 188);
        p
    }

    /// A PES of `body` on `pid` in as many packets as it takes.
    fn ts_pes(pid: u16, stream_id: u8, body: &[u8]) -> Vec<u8> {
        let mut pes = vec![0, 0, 1, stream_id, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1];
        pes.extend_from_slice(body);
        pes.chunks(184).enumerate().flat_map(|(i, c)| ts_packet(pid, i == 0, i as u8, c)).collect()
    }

    #[test]
    fn sound_and_titles_out_of_mpeg_ts() {
        let pat = [0u8, 0, 0xB0, 13, 0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00, 0, 0, 0, 0];
        let pmt = [0u8, 2, 0xB0, 23, 0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0, 0x0F, 0xE1, 0x01, 0xF0, 0, 0x15, 0xE1, 0x02, 0xF0, 0, 0, 0, 0, 0];
        // two ADTS frames as far as the transport stream is concerned
        let es: Vec<u8> = (0..900u32).map(|i| (i * 7) as u8).collect();
        let mut data = ts_packet(0, true, 0, &pat);
        data.extend(ts_packet(0x100, true, 0, &pmt));
        data.extend(ts_pes(0x101, 0xC0, &es[..500]));
        data.extend(ts_pes(0x102, 0xBD, &id3("A Band", "A Song")));
        data.extend(ts_pes(0x101, 0xC0, &es[500..]));
        let mut ts = Ts::default();
        let (audio, title) = segment_audio(&data, None, &mut ts).unwrap();
        assert_eq!(audio, es);
        assert_eq!(title.as_deref(), Some("A Band - A Song"));
        // a segment without the sound read here says what it has
        let ac3 = [0u8, 2, 0xB0, 18, 0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0, 0x81, 0xE1, 0x01, 0xF0, 0, 0, 0, 0, 0];
        let mut data = ts_packet(0, true, 0, &pat);
        data.extend(ts_packet(0x100, true, 0, &ac3));
        assert!(segment_audio(&data, None, &mut Ts::default()).unwrap_err().contains("0x81"));
        // packed audio: frames behind an ID3 tag
        let mut packed = id3("Someone", "Something");
        packed.extend_from_slice(&[0xFF, 0xF1, 1, 2, 3]);
        let (audio, title) = segment_audio(&packed, None, &mut Ts::default()).unwrap();
        assert_eq!((audio, title.as_deref()), (vec![0xFF, 0xF1, 1, 2, 3], Some("Someone - Something")));
    }

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn aac_out_of_fragmented_mp4_as_adts() {
        // AAC-LC, 44.1 kHz, stereo
        let asc = [0x12u8, 0x10];
        let mut es = vec![3u8, 25, 0, 1, 0];
        es.extend_from_slice(&[4, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 2]);
        es.extend_from_slice(&asc);
        es.extend_from_slice(&[6, 1, 2]);
        let mut esds = vec![0u8; 4];
        esds.extend_from_slice(&es);
        let mut mp4a = vec![0u8; 28];
        mp4a.extend(bx(b"esds", &esds));
        let mut stsd = vec![0u8, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(bx(b"mp4a", &mp4a));
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(b"soun");
        hdlr.extend_from_slice(&[0; 13]);
        let mut tkhd = vec![0u8; 12];
        tkhd.extend_from_slice(&7u32.to_be_bytes());
        tkhd.extend_from_slice(&[0; 64]);
        let mdia = [bx(b"hdlr", &hdlr), bx(b"minf", &bx(b"stbl", &bx(b"stsd", &stsd)))].concat();
        let trak = [bx(b"tkhd", &tkhd), bx(b"mdia", &mdia)].concat();
        let trex = [0u32, 7, 1, 1024, 0, 0].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let init = [bx(b"ftyp", b"iso6\0\0\0\0"), bx(b"moov", &[bx(b"trak", &trak), bx(b"mvex", &bx(b"trex", &trex))].concat())].concat();
        let parsed = parse_init(&init).unwrap();
        assert_eq!(parsed, Mp4Init { track: 7, sound: Mp4Sound::Aac(1, 4, 2), default_size: 0 });
        // a fragment of two samples, their offset from the start of moof
        let samples: [Vec<u8>; 2] = [vec![0x21; 300], vec![0x42; 280]];
        let tfhd = [0x0002_0000u32, 7].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let moof_of = |offset: u32| {
            let trun = [0x0000_0201u32, 2, offset, 300, 280].iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
            bx(b"moof", &[bx(b"mfhd", &[0; 8]), bx(b"traf", &[bx(b"tfhd", &tfhd), bx(b"trun", &trun)].concat())].concat())
        };
        let moof_len = moof_of(0).len() as u32;
        let segment = [bx(b"styp", b"msdh\0\0\0\0"), moof_of(moof_len + 8), bx(b"mdat", &samples.concat())].concat();
        let (audio, _) = segment_audio(&segment, Some(&parsed), &mut Ts::default()).unwrap();
        assert_eq!(audio.len(), 7 + 300 + 7 + 280);
        assert_eq!(frames::adts_frame_len(&audio), Some((307, 7)));
        assert_eq!(frames::adts_asc(&audio), asc, "the header carries the configuration of the init section");
        assert_eq!(&audio[7..307], &samples[0][..]);
        assert_eq!(frames::adts_frame_len(&audio[307..]), Some((287, 7)));
        // without its init section it cannot be read
        assert!(segment_audio(&segment, None, &mut Ts::default()).is_err());
    }

    #[test]
    fn he_aac_goes_into_adts_as_its_core() {
        // HE-AAC signalled explicitly: object type 5, 24 kHz core, stereo, 48 kHz out, then LC
        assert_eq!(asc_adts(&[0x2B, 0x11, 0x88]), Some((1, 6, 2)));
        assert_eq!(asc_adts(&[0x12, 0x10]), Some((1, 4, 2)));
        // AAC-ELD (39) has no ADTS form
        assert_eq!(asc_adts(&[0xF8, 0xE6, 0x20]), None);
    }

    /// A web server of the paths in `files`, which a test may change while it runs.
    fn files_server(files: Arc<Mutex<HashMap<String, Vec<u8>>>>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let files = files.clone();
                std::thread::spawn(move || {
                    let mut req = [0u8; 2048];
                    let n = c.read(&mut req).unwrap_or(0);
                    let req = String::from_utf8_lossy(&req[..n]).to_string();
                    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let body = files.lock().get(&path).cloned();
                    let _ = match body {
                        Some(b) => c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes()).and_then(|_| c.write_all(&b)),
                        None => c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    };
                });
            }
        });
        url
    }

    fn open(url: &str, ring: SharedRing, leave: &'static AtomicBool, stop: &'static AtomicBool) -> Hls<'static> {
        let agent = ureq::AgentBuilder::new().timeout_read(Duration::from_secs(5)).build();
        let (text, at) = get(&agent, url, None).unwrap();
        Hls::open(agent, at, String::from_utf8(text).unwrap(), ring, leave, stop).unwrap()
    }

    #[test]
    fn segments_come_one_after_the_other_in_their_own_time() {
        static NO: AtomicBool = AtomicBool::new(false);
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let segs: Vec<Vec<u8>> = (1u8..=3).map(|i| vec![i; 4000]).collect();
        {
            let mut f = files.lock();
            f.insert("/radio/master.m3u8".into(), b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=96000,CODECS=\"mp4a.40.2\"\nmedia.m3u8\n".to_vec());
            f.insert(
                "/radio/media.m3u8".into(),
                b"#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:0.3,\na.aac\n#EXTINF:0.3,title=\"A Song\",artist=\"A Band\"\nb.aac\n#EXTINF:0.3,\nc.aac\n#EXT-X-ENDLIST\n"
                    .to_vec(),
            );
            for (name, s) in ["a", "b", "c"].iter().zip(&segs) {
                f.insert(format!("/radio/{name}.aac"), s.clone());
            }
        }
        let url = files_server(files);
        let ring: SharedRing = Arc::default();
        let t0 = Instant::now();
        let mut hls = open(&format!("{url}/radio/master.m3u8"), ring.clone(), &NO, &NO);
        let mut got = Vec::new();
        let mut first_whole = None;
        let mut buf = [0u8; 1000];
        loop {
            let n = hls.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            if got.len() == 4000 {
                first_whole = Some(t0.elapsed());
            }
        }
        let all = t0.elapsed();
        assert_eq!(got, segs.concat(), "every segment once, in order");
        assert!(first_whole.unwrap() < Duration::from_millis(250), "the first segment at once: {first_whole:?}");
        assert!(all >= Duration::from_millis(520) && all < Duration::from_secs(3), "the others in their time (0.6 s): {all:?}");
        assert_eq!(ring.lock().titles.back().map(|t| t.1.as_str()), Some("A Band - A Song"));
    }

    #[test]
    fn a_live_playlist_is_followed_from_a_few_segments_before_its_end() {
        static NO: AtomicBool = AtomicBool::new(false);
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let playlist = |first: u8, n: u8| {
            let mut t = format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
            for s in first..first + n {
                t.push_str(&format!("#EXTINF:0.2,\ns{s}.aac\n"));
            }
            t.into_bytes()
        };
        {
            let mut f = files.lock();
            for s in 10u8..20 {
                f.insert(format!("/s{s}.aac"), vec![s; 300]);
            }
            f.insert("/live.m3u8".into(), playlist(10, 5));
        }
        let url = files_server(files.clone());
        let mut hls = open(&format!("{url}/live.m3u8"), Arc::default(), &NO, &NO);
        let mut seen: Vec<u8> = Vec::new();
        let mut buf = [0u8; 100];
        let t0 = Instant::now();
        while !seen.ends_with(&[17]) && t0.elapsed() < Duration::from_secs(8) {
            let n = hls.read(&mut buf).unwrap();
            for &b in &buf[..n] {
                if seen.last() != Some(&b) {
                    seen.push(b);
                }
            }
            if seen.ends_with(&[14]) {
                // the playlist moves on
                files.lock().insert("/live.m3u8".into(), playlist(13, 5));
            }
        }
        assert_eq!(seen, [12, 13, 14, 15, 16, 17], "three before the end, then what comes, each once");
    }
}
