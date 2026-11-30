//! A station coming in from a partner, already encoded: EDI from their encoder (it connects here,
//! or DABforge connects to a DABforge that gives the station), or one service cut out of the EDI of
//! their whole mux. Every frame of 24 ms goes to the sink as it is; the mux buffers.

use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use magicdab_dab::crc::check_crc16;
use magicdab_dab::eti::StreamParser;
use magicdab_dab::fig::FigParser;
use magicdab_dab::mot::MotDecoder;
use magicdab_dab::packet::PacketDecoder;
use magicdab_dab::spi;

use crate::give::{connect, host_port, unix_ms, unix_now, SharedState};
use crate::sti;

/// Where the frames go: a frame of the sub-channel and the peaks of its sound, when known.
pub type Sink = Arc<dyn Fn(&[u8], Option<(i16, i16)>) + Send + Sync>;

/// One frame of STI-D into the sink, when it has the size the sub-channel takes.
fn deliver(f: &sti::Frame, frame_len: usize, sink: &Sink, state: &SharedState) {
    let mut st = state.lock();
    st.bitrate = Some((f.data.len() / 3) as u32);
    if let Some((name, _)) = &f.sender {
        if st.sender.as_deref() != Some(name) {
            st.sender = Some(name.clone());
        }
    }
    if f.data.len() != frame_len {
        st.lost += 1;
        st.error = Some(format!("frames of {} kbps come in, {} kbps is set here", f.data.len() / 3, frame_len / 3));
        return;
    }
    st.frames += 1;
    st.last = Some(unix_now());
    st.delay_ms = f.time.map(|t| unix_ms() as i64 - sti::unix_ms_of(t) as i64);
    st.error = None;
    drop(st);
    sink(&f.data, f.levels);
}

/// Reads one connection to its end. `current`: the number of the connection that counts; a
/// newer one takes over (an encoder that came back before its first connection timed out).
fn read_sti(mut s: TcpStream, mine: u64, current: &AtomicU64, frame_len: usize, sink: &Sink, state: &SharedState, stop: &AtomicBool) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut stream = sti::Stream::default();
    let mut buf = vec![0u8; 16 * 1024];
    while !stop.load(Ordering::Relaxed) && current.load(Ordering::Relaxed) == mine {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => stream.push(&buf[..n], |f| deliver(&f, frame_len, sink, state)),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                state.lock().error = Some("connected, but nothing comes".into());
            }
            Err(_) => break,
        }
    }
}

fn up(state: &SharedState, peer: Option<String>) {
    let mut st = state.lock();
    st.connected = true;
    st.peer = peer;
    st.since = Some(unix_now());
    st.error = None;
}

fn down(state: &SharedState, why: Option<String>) {
    let mut st = state.lock();
    st.connected = false;
    st.since = None;
    if why.is_some() {
        st.error = why;
    }
}

/// EDI from an encoder that connects here (odr-audioenc -e, a DABforge that gives the station).
pub fn edi_listen(listen: &str, allow: Vec<String>, frame_len: usize, sink: Sink, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let listen = host_port(listen);
    let listener = TcpListener::bind(&listen)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new().name(format!("take {listen}")).spawn(move || {
        let current = Arc::new(AtomicU64::new(0));
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((s, from)) => {
                    if !dabforge_config::partner::allowed(&allow, from.ip()) {
                        state.lock().error = Some(format!("{} tried to connect: not an address of this partner", from.ip()));
                        continue;
                    }
                    let _ = s.set_nonblocking(false);
                    let mine = current.fetch_add(1, Ordering::Relaxed) + 1;
                    up(&state, Some(from.ip().to_string()));
                    let (cur, sink, st, sp) = (current.clone(), sink.clone(), state.clone(), stop.clone());
                    let _ = std::thread::Builder::new().name(format!("take {from}")).spawn(move || {
                        read_sti(s, mine, &cur, frame_len, &sink, &st, &sp);
                        if cur.load(Ordering::Relaxed) == mine {
                            down(&st, Some("the encoder went away".into()));
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(200)),
                Err(e) => {
                    state.lock().error = Some(format!("{listen}: {e}"));
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    })?;
    Ok(())
}

/// EDI from a DABforge that gives the station and listens ("host:port").
pub fn edi_connect(to: &str, frame_len: usize, sink: Sink, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let to = host_port(to);
    std::thread::Builder::new().name(format!("take {to}")).spawn(move || {
        let current = AtomicU64::new(0);
        while !stop.load(Ordering::Relaxed) {
            match connect(&to) {
                Ok(s) => {
                    up(&state, s.peer_addr().ok().map(|a| a.to_string()));
                    read_sti(s, 0, &current, frame_len, &sink, &state, &stop);
                    down(&state, Some(format!("{to}: the connection ended")));
                }
                Err(e) => down(&state, Some(format!("{to}: {e}"))),
            }
            for _ in 0..30 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    })?;
    Ok(())
}

/// The sub-channel of a programme service in the FIC seen so far.
fn subchannel_of(figs: &FigParser, sid: u32) -> Option<(u8, u16)> {
    let svc = figs.ensemble.services.get(&sid)?;
    let comp = svc.components.iter().find(|c| c.tmid == 0 && c.primary).or_else(|| svc.components.iter().find(|c| c.tmid == 0))?;
    let id = comp.subch_id?;
    let sub = figs.ensemble.subchannels.get(&id)?;
    Some((id, sub.bitrate))
}

/// What the programme guide (SPI) of a mux says about one of its stations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Guide {
    pub short_name: Option<String>,
    pub medium_name: Option<String>,
    pub description: Option<String>,
    /// logos as they are sent there: width, height, the file
    pub logos: Vec<(u32, u32, Vec<u8>)>,
}

/// Told whenever the guide's entry of the station changes.
pub type OnGuide = Arc<dyn Fn(Guide) + Send + Sync>;

/// Reads the guide of a mux out of its packet data: the document and the files it names.
#[derive(Default)]
struct GuideReader {
    /// the sub-channel and the packet address the guide is on
    at: Option<(u8, u16)>,
    packets: PacketDecoder,
    mot: MotDecoder,
    doc: Option<spi::Element>,
    files: std::collections::HashMap<String, Vec<u8>>,
    last: Option<Guide>,
}

impl GuideReader {
    /// One frame of the mux. The entry of `sid` when it changed with this frame.
    fn frame(&mut self, figs: &FigParser, streams: &[(u8, Vec<u8>)], sid: u32) -> Option<Guide> {
        let e = &figs.ensemble;
        let at = e.services.values().flat_map(|s| &s.components).find(|c| c.tmid == 3 && c.user_apps.iter().any(|u| u.ua_type == 7)).and_then(|c| Some((c.subch_id?, c.packet_address?)))?;
        if self.at != Some(at) {
            *self = GuideReader { at: Some(at), last: self.last.take(), ..Default::default() };
        }
        let (_, data) = streams.iter().find(|(id, _)| *id == at.0)?;
        let mut objects = Vec::new();
        let mot = &mut self.mot;
        self.packets.push(data, |addr, dg| {
            if addr == at.1 {
                mot.process(&dg, &mut objects);
            }
        });
        if objects.is_empty() {
            return None;
        }
        let ueid = (u32::from(e.ecc.unwrap_or(0)) << 16) | u32::from(e.eid.unwrap_or(0));
        for o in objects {
            if o.is_image() {
                self.files.insert(o.content_name.clone(), o.body);
            } else if let Some(doc) = spi::decode(&o.body, ueid).filter(|d| d.name == "serviceInformation") {
                self.doc = Some(doc);
            }
        }
        let doc = self.doc.as_ref()?;
        let info = spi::services(doc).into_iter().find(|s| s.bearers.iter().any(|b| spi::parse_bearer(b).is_some_and(|(_, _, there, _)| there == sid)))?;
        // a logo is there once its file came round too
        let file = |url: &str| self.files.get(url).or_else(|| self.files.get(url.rsplit('/').next().unwrap_or(url)));
        let guide = Guide {
            short_name: info.short_name,
            medium_name: info.medium_name,
            description: info.description,
            logos: info.logos.iter().filter(|l| l.width > 0 && l.height > 0).filter_map(|l| Some((u32::from(l.width), u32::from(l.height), file(&l.url)?.clone()))).collect(),
        };
        if self.last.as_ref() == Some(&guide) {
            return None;
        }
        self.last = Some(guide.clone());
        Some(guide)
    }
}

/// One service cut out of the EDI of a whole mux ("host:port" of its EDI output over TCP): the
/// frames of its sub-channel as they are, the sound and the PAD untouched. `guide`: also what
/// the programme guide of that mux says about the station, told when it is known and when it
/// changes.
pub fn mux_cut(to: &str, sid: u32, frame_len: usize, sink: Sink, guide: Option<OnGuide>, state: SharedState, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let to = host_port(to);
    std::thread::Builder::new().name(format!("cut {to}")).spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match connect(&to) {
                Ok(mut s) => {
                    up(&state, s.peer_addr().ok().map(|a| a.to_string()));
                    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut parser = StreamParser::new(true);
                    let mut figs = FigParser::new();
                    let mut reader = GuideReader::default();
                    let mut buf = vec![0u8; 32 * 1024];
                    let mut frames = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        let n = match s.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        parser.push(&buf[..n], |f| {
                            for fib in f.fic.chunks_exact(32) {
                                if check_crc16(fib) {
                                    figs.parse_fib(&fib[..30]);
                                }
                            }
                            frames += 1;
                            if let Some(tell) = &guide {
                                if let Some(g) = reader.frame(&figs, &f.streams, sid) {
                                    tell(g);
                                }
                            }
                            let Some((subch, kbps)) = subchannel_of(&figs, sid) else {
                                // the list of services goes round within a second or two
                                if frames > 250 {
                                    state.lock().error = Some(format!("no service {sid:04X} in that mux"));
                                }
                                return;
                            };
                            let Some((_, data)) = f.streams.iter().find(|(id, _)| *id == subch) else { return };
                            let mut st = state.lock();
                            st.bitrate = Some(u32::from(kbps));
                            if data.len() != frame_len {
                                st.lost += 1;
                                st.error = Some(format!("the service is {} kbps there, {} kbps is set here", data.len() / 3, frame_len / 3));
                                return;
                            }
                            st.frames += 1;
                            st.last = Some(unix_now());
                            st.error = None;
                            drop(st);
                            sink(data, None);
                        });
                    }
                    down(&state, Some(format!("{to}: the connection ended")));
                }
                Err(e) => down(&state, Some(format!("{to}: {e}"))),
            }
            for _ in 0..30 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    })?;
    Ok(())
}

/// A programme service of a mux looked at, as the form that takes it needs it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Seen {
    pub sid: u32,
    pub label: String,
    pub short_label: String,
    /// kbps of its sub-channel
    pub bitrate: u32,
    /// e.g. "EEP 3-A"
    pub protection: String,
    pub pty: Option<u8>,
    pub language: Option<u8>,
    /// DAB+ (not the older MP2)
    pub dabplus: bool,
    /// it announces slides
    pub slideshow: bool,
}

/// What a look at the EDI of a mux found.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Look {
    pub connected: bool,
    pub error: Option<String>,
    pub eid: Option<u16>,
    pub ecc: Option<u8>,
    pub label: String,
    /// the mux sends a programme guide (SPI)
    pub guide: bool,
    pub services: Vec<Seen>,
}

fn seen(figs: &FigParser) -> Vec<Seen> {
    let e = &figs.ensemble;
    e.services
        .values()
        .filter_map(|s| {
            let c = s.components.iter().find(|c| c.tmid == 0 && c.primary).or_else(|| s.components.iter().find(|c| c.tmid == 0))?;
            let sub = e.subchannels.get(&c.subch_id?)?;
            let label = s.label.as_ref()?;
            Some(Seen {
                sid: s.sid,
                label: label.text.trim().to_string(),
                short_label: label.short.trim().to_string(),
                bitrate: u32::from(sub.bitrate),
                protection: sub.protection_label.clone(),
                pty: s.pty,
                language: s.language,
                dabplus: c.is_dabplus(),
                slideshow: c.user_apps.iter().any(|u| u.ua_type == 2),
            })
        })
        .collect()
}

/// Connects to the EDI output of a mux ("host:port") and says what programme services it carries:
/// their names, SIds and bitrates, so that one can be taken without typing them in.
pub fn look(to: &str, wait: Duration) -> Look {
    let to = host_port(to);
    let mut s = match connect(&to) {
        Ok(s) => s,
        Err(e) => return Look { error: Some(format!("{to}: {e}")), ..Default::default() },
    };
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let started = std::time::Instant::now();
    let mut parser = StreamParser::new(true);
    let mut figs = FigParser::new();
    let mut buf = vec![0u8; 32 * 1024];
    let mut frames = 0u32;
    // names go round once a second, the rest more often: a little longer than that
    while started.elapsed() < wait {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => parser.push(&buf[..n], |f| {
                frames += 1;
                for fib in f.fic.chunks_exact(32) {
                    if check_crc16(fib) {
                        figs.parse_fib(&fib[..30]);
                    }
                }
            }),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
        let all_named = !figs.ensemble.services.is_empty() && figs.ensemble.services.values().all(|x| x.label.is_some());
        if frames > 100 && all_named && figs.ensemble.label.is_some() {
            break;
        }
    }
    if frames == 0 {
        return Look { connected: true, error: Some(format!("{to}: connected, but no EDI of a mux comes from there")), ..Default::default() };
    }
    let mut services = seen(&figs);
    services.sort_by_key(|a| a.label.to_lowercase());
    let guide = figs.ensemble.services.values().flat_map(|s| &s.components).any(|c| c.tmid == 3 && c.user_apps.iter().any(|u| u.ua_type == 7));
    Look { connected: true, error: None, eid: figs.ensemble.eid, ecc: figs.ensemble.ecc, guide, label: figs.ensemble.label.as_ref().map(|l| l.text.trim().to_string()).unwrap_or_default(), services }
}
