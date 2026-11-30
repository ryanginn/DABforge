//! The bridge at a transmitter: the multiplex comes in as EDI over a link that may lose packets
//! (UDP with PFT and Reed-Solomon, or TCP), waits in a buffer of a few seconds and goes out as ETI
//! over ZeroMQ, the way ODR-DabMux sends it, to a modulator that connects (odr-dabmod, EasyDAB).
//! Every frame goes through with what it carried: its count, the signalling channel and the time
//! stamp of a single-frequency network.

pub mod deti;
pub mod page;

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dabforge_mux::output::ZmqServer;
use dabforge_mux::pft::{Assembler, Gate, Senders};
use magicdab_dab::crc::check_crc16;
use magicdab_dab::fig::FigParser;
use parking_lot::Mutex;
use serde::Serialize;

use deti::Deti;

#[derive(Debug, Clone)]
pub struct Options {
    /// where the multiplex comes from: "udp://:9000", "udp://@239.1.2.3:9000" (a multicast
    /// group), "udp://192.168.1.2@239.1.2.3:9000" (on that interface) or "tcp://host:9000"
    pub edi: String,
    /// where modulators connect: "0.0.0.0:9100"
    pub zmq: String,
    /// how much of the multiplex waits here before it goes on
    pub buffer_ms: u32,
    /// ODR's metadata after the frames (the time of each frame): a single-frequency network
    pub metadata: bool,
    /// whose datagrams are taken: an address (the mux), "first" (the first sender heard, until
    /// it is silent for some seconds), or nothing for anyone. EDI in datagrams carries no proof
    /// of its sender.
    pub from: Option<String>,
}

/// How the bridge is doing.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub input: String,
    pub output: String,
    /// seconds since 1970
    pub started: u64,
    pub now: u64,
    /// frames arrive (one came within the last two seconds)
    pub receiving: bool,
    /// the sender, with EDI over TCP
    pub peer: Option<String>,
    pub datagrams: u64,
    /// datagrams of other senders than the one that is taken
    pub refused: u64,
    pub fragments: u64,
    /// frames of the multiplex that arrived
    pub frames_in: u64,
    /// of those, how many Reed-Solomon had to put together from what was left
    pub repaired: u64,
    /// frames that did not arrive at all, or too late for their turn
    pub missing: u64,
    pub late: u64,
    /// what waits in the buffer now, and what it is kept at
    pub buffer_ms: u32,
    pub target_ms: u32,
    /// times the buffer ran empty and filled again
    pub underruns: u64,
    pub frames_out: u64,
    /// modulators connected
    pub clients: usize,
    /// the frames carry time stamps
    pub tist: bool,
    pub mux: String,
    pub eid: Option<u16>,
    pub services: usize,
    pub error: Option<String>,
}

pub type SharedStats = Arc<Mutex<Stats>>;

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Frames in the order of their count, however they arrive.
#[derive(Default)]
struct Buffer {
    frames: BTreeMap<u64, Deti>,
    /// the newest frame seen: its place in the order, and its count
    newest: Option<(u64, u16)>,
    /// the next one to go out
    next: Option<u64>,
    playing: bool,
    late: u64,
}

impl Buffer {
    fn push(&mut self, d: Deti) {
        // the count goes round at 5000: the place in the order is counted on from the newest one.
        // The first place is a multiple of 5000 and of 4, so place and count stay in step.
        let at = match self.newest {
            None => 1_000_000 + u64::from(d.dlfc),
            Some((place, count)) => {
                let mut step = i64::from(d.dlfc) - i64::from(count);
                if step > 2500 {
                    step -= 5000;
                } else if step < -2500 {
                    step += 5000;
                }
                (place as i64 + step).max(0) as u64
            }
        };
        if self.newest.is_none_or(|(place, _)| at > place) {
            self.newest = Some((at, d.dlfc));
        }
        if self.next.is_some_and(|n| at < n) {
            self.late += 1;
            return;
        }
        self.frames.insert(at, d);
    }

    /// What waits, from the next frame to go out to the newest one.
    fn span_ms(&self) -> u32 {
        match (self.next.or_else(|| self.frames.keys().next().copied()), self.newest) {
            (Some(first), Some((last, _))) if last >= first && !self.frames.is_empty() => ((last - first + 1) * 24) as u32,
            _ => 0,
        }
    }
}

fn bind_udp(spec: &str) -> std::io::Result<UdpSocket> {
    // "[interface]@group:port" for multicast, "[address]:port" else
    let (left, group) = match spec.split_once('@') {
        Some((iface, rest)) => (iface, Some(rest)),
        None => ("", None),
    };
    let target = group.unwrap_or(spec);
    let (host, port) = target.rsplit_once(':').ok_or_else(|| std::io::Error::other(format!("'{spec}' has no port")))?;
    let port: u16 = port.parse().map_err(|_| std::io::Error::other(format!("'{spec}': the port is not a number")))?;
    match group {
        Some(_) => {
            let group: Ipv4Addr = host.parse().map_err(|_| std::io::Error::other(format!("'{host}' is not a multicast group")))?;
            let iface: Ipv4Addr = if left.is_empty() { Ipv4Addr::UNSPECIFIED } else { left.parse().map_err(|_| std::io::Error::other(format!("'{left}' is not an address of this machine")))? };
            let s = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?;
            s.join_multicast_v4(&group, &iface)?;
            Ok(s)
        }
        None => {
            let host = if host.is_empty() { "0.0.0.0" } else { host };
            UdpSocket::bind((host, port))
        }
    }
}

/// What a frame that arrived means for the buffer and the page.
struct Intake {
    buffer: Arc<Mutex<Buffer>>,
    stats: SharedStats,
    figs: FigParser,
    seen: u64,
}

impl Intake {
    fn packet(&mut self, af: &[u8]) {
        let Some(d) = deti::read(af) else { return };
        for fib in d.fic.chunks_exact(32) {
            if check_crc16(fib) {
                self.figs.parse_fib(&fib[..30]);
            }
        }
        self.seen += 1;
        let tist = d.time.is_some();
        self.buffer.lock().push(d);
        let mut st = self.stats.lock();
        st.frames_in += 1;
        st.tist = tist;
        st.now = unix_now();
        // the name of the mux now and then: it changes seldom
        if self.seen % 100 == 1 {
            let e = &self.figs.ensemble;
            st.mux = e.label.as_ref().map(|l| l.text.trim().to_string()).unwrap_or_default();
            st.eid = e.eid;
            st.services = e.services.len();
        }
    }
}

fn receive_udp(sock: UdpSocket, mut intake: Intake, stop: Arc<AtomicBool>, mut gate: Gate) {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
    let mut asm = Assembler::default();
    let mut buf = vec![0u8; 65_536];
    while !stop.load(Ordering::Relaxed) {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        if !gate.takes(from.ip(), Instant::now()) {
            intake.stats.lock().refused = gate.refused;
            continue;
        }
        asm.push(&buf[..n], |af| intake.packet(&af));
        let mut st = intake.stats.lock();
        st.datagrams += 1;
        st.fragments = asm.counts.fragments;
        st.repaired = asm.counts.repaired;
        st.peer = gate.sender().map(|a| a.to_string());
    }
}

fn receive_tcp(to: String, mut intake: Intake, stop: Arc<AtomicBool>) {
    use std::net::ToSocketAddrs;
    while !stop.load(Ordering::Relaxed) {
        let conn =
            to.to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or_else(|| std::io::Error::other("no address")).and_then(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(4)));
        match conn {
            Ok(mut s) => {
                {
                    let mut st = intake.stats.lock();
                    st.peer = s.peer_addr().ok().map(|a| a.to_string());
                    st.error = None;
                }
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut cut = deti::AfStream::default();
                let mut buf = vec![0u8; 32 * 1024];
                while !stop.load(Ordering::Relaxed) {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => cut.push(&buf[..n], |af| intake.packet(af)),
                    }
                }
                let mut st = intake.stats.lock();
                st.peer = None;
                st.error = Some(format!("{to}: the connection ended"));
            }
            Err(e) => intake.stats.lock().error = Some(format!("{to}: {e}")),
        }
        for _ in 0..20 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Starts the bridge: one thread takes the multiplex in, one sends it on. Returns at once.
pub fn start(opts: &Options, stats: SharedStats, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let buffer: Arc<Mutex<Buffer>> = Arc::default();
    let target_ms = opts.buffer_ms.clamp(100, 60_000);
    {
        let mut st = stats.lock();
        st.input = opts.edi.clone();
        st.output = opts.zmq.clone();
        st.started = unix_now();
        st.target_ms = target_ms;
    }
    let senders = Senders::parse(opts.from.as_deref().unwrap_or("")).map_err(|e| std::io::Error::other(format!("the sender to take: {e}")))?;
    let mut zmq = ZmqServer::bind(&opts.zmq, opts.metadata)?;
    let intake = Intake { buffer: buffer.clone(), stats: stats.clone(), figs: FigParser::new(), seen: 0 };
    let sp = stop.clone();
    if let Some(spec) = opts.edi.strip_prefix("udp://") {
        let sock = bind_udp(spec)?;
        std::thread::Builder::new().name("bridge-in".into()).spawn(move || receive_udp(sock, intake, sp, Gate::new(senders)))?;
    } else if let Some(to) = opts.edi.strip_prefix("tcp://") {
        let to = to.to_string();
        std::thread::Builder::new().name("bridge-in".into()).spawn(move || receive_tcp(to, intake, sp))?;
    } else {
        return Err(std::io::Error::other(format!("'{}': the input is udp://[address]:port, udp://[interface]@group:port or tcp://host:port", opts.edi)));
    }
    std::thread::Builder::new().name("bridge-out".into()).spawn(move || {
        let target = u64::from(target_ms / 24);
        let mut tick = Instant::now();
        let (mut out, mut missing, mut underruns) = (0u64, 0u64, 0u64);
        let mut last_in = (0u64, Instant::now());
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if tick > now {
                std::thread::sleep(tick - now);
            } else if now - tick > Duration::from_millis(500) {
                // far behind (the machine slept): from now on again
                tick = now;
            }
            let (frame, fill, late) = {
                let mut b = buffer.lock();
                if !b.playing && u64::from(b.span_ms() / 24) >= target {
                    b.playing = true;
                    b.next = b.frames.keys().next().copied();
                }
                let mut frame = None;
                if b.playing {
                    if let Some(n) = b.next {
                        match b.frames.remove(&n) {
                            Some(d) => frame = Some((n, d)),
                            // a hole: the frame did not come in time, its turn passes
                            None if !b.frames.is_empty() => missing += 1,
                            // nothing left: wait until the buffer has filled again
                            None => {
                                b.playing = false;
                                b.next = None;
                                b.newest = None;
                                underruns += 1;
                            }
                        }
                        if b.playing {
                            b.next = Some(n + 1);
                        }
                    }
                }
                // an output that stood still must not let the buffer grow without end
                while b.frames.len() as u64 > 2 * target + 250 {
                    b.frames.pop_first();
                }
                (frame, b.span_ms(), b.late)
            };
            if let Some((n, d)) = frame {
                zmq.send(n, &d.eti(), d.time);
                out += 1;
            }
            // the sender's clock sets the pace: a little faster when more waits than should, a
            // little slower when less (half a percent at most)
            let error = i64::from(fill / 24) - target as i64;
            let period = 24_000 - (error * 2).clamp(-120, 120);
            tick += Duration::from_micros(period as u64);
            if out % 21 == 0 || frame_is_none_tick(out) {
                let mut st = stats.lock();
                if st.frames_in != last_in.0 {
                    last_in = (st.frames_in, Instant::now());
                }
                st.receiving = last_in.1.elapsed() < Duration::from_secs(2) && st.frames_in > 0;
                st.buffer_ms = fill;
                st.frames_out = out;
                st.missing = missing;
                st.late = late;
                st.underruns = underruns;
                st.clients = zmq.clients();
                st.now = unix_now();
            }
        }
    })?;
    Ok(())
}

/// Runs the bridge until the program is stopped: the two threads of `start`, the status page when
/// an address for it is given, and a line in the log every minute.
pub fn run(opts: Options, page: Option<String>) -> std::io::Result<()> {
    let stats = SharedStats::default();
    let stop = Arc::new(AtomicBool::new(false));
    start(&opts, stats.clone(), stop.clone())?;
    eprintln!("bridge: EDI from {}, ETI over ZeroMQ at {}, {} ms of buffer{}", opts.edi, opts.zmq, opts.buffer_ms, if opts.metadata { ", with the time of each frame" } else { "" });
    if opts.edi.starts_with("udp://") {
        match opts.from.as_deref().map(str::trim).filter(|f| !f.is_empty() && *f != "any") {
            Some("first") => eprintln!("bridge: datagrams of the first sender heard only, until it is silent for {} s", dabforge_mux::pft::SILENT.as_secs()),
            Some(address) => eprintln!("bridge: datagrams from {address} only"),
            None => eprintln!("bridge: datagrams from anyone are taken (--from names the mux)"),
        }
    }
    if let Some(addr) = &page {
        page::serve(addr, stats.clone(), stop.clone())?;
        eprintln!("bridge: status page at http://{addr}/");
    }
    loop {
        std::thread::sleep(Duration::from_secs(60));
        let s = stats.lock().clone();
        eprintln!(
            "bridge: {} in, {} out, {} made good, {} lost, buffer {} ms, {} connected{}",
            s.frames_in,
            s.frames_out,
            s.repaired,
            s.missing,
            s.buffer_ms,
            s.clients,
            if s.receiving { "" } else { ", NOTHING COMES IN" }
        );
    }
}

/// While nothing goes out the page is still brought up to date, about twice a second.
fn frame_is_none_tick(_out: u64) -> bool {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed) % 21 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(dlfc: u16) -> Deti {
        Deti {
            dlfc,
            stat: 0xFF,
            mid: 1,
            fp: (dlfc % 8) as u8,
            mnsc: 0xFFFF,
            time: Some((5, 849_000_000, u32::from(dlfc) * 393_216 % 16_384_000)),
            fic: vec![0; 96],
            streams: vec![deti::Est { subch_id: 3, sad: 0, tpl: 0x22, data: vec![dlfc as u8; 288] }],
        }
    }

    #[test]
    fn frames_keep_their_order_over_the_turn_of_the_count() {
        let mut b = Buffer::default();
        // out of order, and past 4999 back to 0
        for dlfc in [4996, 4998, 4997, 4999, 1, 0, 2] {
            b.push(frame(dlfc));
        }
        let order: Vec<u16> = b.frames.values().map(|d| d.dlfc).collect();
        assert_eq!(order, [4996, 4997, 4998, 4999, 0, 1, 2]);
        // the place in the order goes with the count: both a multiple of four together
        assert!(b.frames.iter().all(|(place, d)| place % 4 == u64::from(d.dlfc % 4) && place % 5000 == u64::from(d.dlfc)));
        assert_eq!(b.span_ms(), 7 * 24);
        // one that comes after its turn is counted, not sent
        b.next = Some(*b.frames.keys().nth(2).unwrap());
        b.push(frame(4996));
        assert_eq!(b.late, 1);
    }

    #[test]
    fn a_frame_goes_from_edi_to_eti_with_what_it_carried() {
        let d = frame(1234);
        let streams: Vec<dabforge_mux::framing::Stream> = d.streams.iter().map(|s| dabforge_mux::framing::Stream { subch_id: s.subch_id, sad: s.sad, tpl: s.tpl, data: &s.data }).collect();
        // as a mux sends it
        let af = dabforge_mux::framing::edi_af(7, 1234, &d.fic, &streams, d.time);
        let back = deti::read(&af).expect("a frame");
        assert_eq!((back.dlfc, back.fp, back.mid, back.time), (1234, (1234 % 8) as u8, 1, d.time));
        assert_eq!(back.streams, d.streams);
        // and on as ETI: a frame a receiver reads, with the count, the phase and the time in place
        let eti = back.eti();
        assert_eq!(eti.len(), 6144);
        assert_eq!(eti[4], (1234 % 250) as u8);
        assert_eq!(eti[6] >> 5, (1234 % 8) as u8);
        let parsed = magicdab_dab::eti::parse_eti(&eti).expect("ETI");
        assert_eq!(parsed.streams, vec![(3u8, d.streams[0].data.clone())]);
        let len = dabforge_mux::framing::eti_len(&eti);
        assert_eq!(&eti[len - 4..len - 1], &d.time.unwrap().2.to_be_bytes()[1..]);
    }
}
