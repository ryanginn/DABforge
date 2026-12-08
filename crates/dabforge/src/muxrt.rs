//! Running muxes: inputs per sub-channel, one frame every 24 ms, EDI and ETI to the outputs. A mux
//! that runs moves to a changed config without stopping: what did not change plays on.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dabforge_config::{Config, Input, Mux, Output, Subchannel, SubchannelKind};
use dabforge_mux::input::{self, FileInput, QueueInput, SharedQueue};
use dabforge_mux::output::{ClientInfo, TcpServer, ZmqServer};
use dabforge_mux::packet::PacketFileInput;
use dabforge_mux::{Change, Multiplexer, SubInput, SubStats};
use parking_lot::Mutex;
use serde::Serialize;

use crate::runtime::{retry_bind, Later, Wiring};

#[path = "odrmux.rs"]
pub(crate) mod odr;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubView {
    pub id: String,
    pub subch_id: u8,
    pub frames: u64,
    pub underruns: u64,
    /// frames thrown away: the sender was faster than the mux
    pub dropped: u64,
    pub buffered: usize,
    pub level: (i16, i16),
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceView {
    pub id: String,
    pub sid: u32,
    pub label: String,
    /// switched on (by hand / config)
    pub enabled: bool,
    /// on the service list now
    pub signalled: bool,
    /// why not: "off", "no audio"
    pub reason: Option<String>,
    /// seconds without audio (None: audio is there or unknown)
    pub no_audio_s: Option<u64>,
    pub hide_when_silent_s: Option<u32>,
}

/// Who takes a TCP output now.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientView {
    /// its address and port
    pub addr: String,
    /// the output it is connected to ("EDI 0.0.0.0:13000")
    pub output: String,
    /// seconds it has been connected
    pub for_s: u64,
    /// bytes sent to it
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MuxStats {
    pub id: String,
    pub services: Vec<ServiceView>,
    pub frames: u64,
    /// frames sent late (the clock fell behind more than one frame)
    pub late: u64,
    pub subs: Vec<SubView>,
    pub clients: Vec<ClientView>,
    /// seconds until a change that receivers were told about applies
    pub change_in_s: Option<u32>,
    /// the silence guard holds the outputs: nothing goes to the receivers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
    /// announcements on air now
    pub announcing: Vec<Announcing>,
    /// what makes the multiplex: "odr" (ODR-DabMux) or "builtin"
    pub engine: &'static str,
}

/// One type of announcement on air.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Announcing {
    pub cluster: u8,
    /// "traffic", "news", ... or "alarm"
    #[serde(rename = "type")]
    pub kind: String,
    /// the service that carries it
    pub service: String,
    /// seconds until it ends by itself
    pub left_s: u64,
}

/// Outputs held by the silence guard.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// since when (seconds since 1970)
    pub since: u64,
    /// the stations it waits for
    pub sources: Vec<String>,
    /// seconds of sound after which the outputs go on again
    pub start_after_s: u32,
}

/// One sub-channel of a running mux: what feeds it.
#[derive(Clone)]
struct SubRt {
    cfg: Subchannel,
    queue: Option<SharedQueue>,
    /// ends what belongs to it alone (a listener, the thread that makes its data)
    stop: Arc<AtomicBool>,
    /// the packets of the data it makes (the programme guide, Journaline), as they are now
    packets: Option<Arc<Mutex<Vec<u8>>>>,
}

#[derive(Clone)]
pub struct MuxRt {
    pub id: String,
    pub stats: Arc<Mutex<MuxStats>>,
    pub announcements: Arc<Mutex<Vec<dabforge_mux::Announcement>>>,
    /// service id -> SubChId of its first component
    pub service_subch: Vec<(String, u8)>,
    /// the silence guard holds the output
    pub muted: Arc<AtomicBool>,
    pub alarm: bool,
    /// SIds off the service list (written by the watcher)
    pub hidden: Arc<Mutex<BTreeSet<u32>>>,
    /// SIds switched off by hand
    pub manual_off: Arc<Mutex<BTreeSet<u32>>>,
    /// SIds that have not had audio yet since they came: off the list until it is there
    pub awaited: Arc<Mutex<BTreeSet<u32>>>,
    /// since when each service has had no audio
    pub silent_since: Arc<Mutex<HashMap<u32, Instant>>>,
    /// seconds of sound in a row, for the silence guard
    pub guard_sound: Arc<std::sync::atomic::AtomicU32>,
    /// input queues per sub-channel id
    pub queues: Vec<(String, SharedQueue)>,
    /// the config it runs
    cfg: Mux,
    subs: Vec<SubRt>,
    outs: Arc<Mutex<Vec<(Output, Out)>>>,
    orders: std::sync::mpsc::Sender<Order>,
    /// seconds until the change that receivers are being told about applies (0: none)
    change_s: Arc<std::sync::atomic::AtomicU32>,
    stop: Arc<AtomicBool>,
    /// ODR-DabMux makes the multiplex (else DABforge's own, in the thread above)
    odr: Option<Arc<odr::OdrRt>>,
}

/// A config for the mux thread to move to.
struct Order {
    mux: Mux,
    inputs: Vec<(String, Box<dyn SubInput>)>,
    queues: Vec<(String, SharedQueue)>,
    answer: std::sync::mpsc::Sender<Result<Change, String>>,
}

/// EDI over UDP to one destination.
struct UdpOut {
    sock: std::net::UdpSocket,
    /// cut into PF fragments
    pft: bool,
    /// fragments that may get lost and the frame still arrive
    fec: u8,
    pseq: u16,
}

impl UdpOut {
    fn send(&mut self, af: &[u8]) {
        if !self.pft {
            let _ = self.sock.send(af);
            return;
        }
        for d in dabforge_mux::pft::write(self.pseq, af, self.fec) {
            let _ = self.sock.send(&d);
        }
        self.pseq = self.pseq.wrapping_add(1);
    }
}

enum Out {
    Edi(TcpServer),
    /// ETI(NI) frames over TCP (odr-dabmod: input = tcp://host:port)
    Eti(TcpServer),
    /// ETI over ZMQ (odr-dabmod: input zmq+tcp://host:port, EasyDAB)
    Zmq(ZmqServer),
    File(std::fs::File),
    /// AF packets as datagrams, or cut into fragments (PFT) that each fit one, with Reed-Solomon
    /// over them when losses are to be made good (a radio link)
    Udp(UdpOut),
}

fn open_output(o: &Output) -> std::io::Result<Out> {
    Ok(match o {
        Output::EdiTcp { listen } => Out::Edi(retry_bind(|| TcpServer::bind(listen))?),
        Output::EtiTcp { listen } => Out::Eti(retry_bind(|| TcpServer::bind(&listen.replace('*', "0.0.0.0")))?),
        Output::Zmq { bind, metadata } => Out::Zmq(retry_bind(|| ZmqServer::bind(bind, *metadata))?),
        Output::File { path } => Out::File(std::fs::OpenOptions::new().create(true).append(true).open(path)?),
        Output::EdiUdp { destination, source_port, pft, fec } => {
            let sock = retry_bind(|| std::net::UdpSocket::bind(("0.0.0.0", source_port.unwrap_or(0))))?;
            sock.connect(destination)?;
            let fec = fec.unwrap_or(0).min(5);
            Out::Udp(UdpOut { sock, pft: *pft || fec > 0, fec, pseq: 0 })
        }
    })
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Frames that belong together in a sub-channel of this kind.
fn group_of(kind: SubchannelKind) -> usize {
    if kind == SubchannelKind::DabPlus {
        5
    } else {
        1
    }
}

/// Whether the input of a sub-channel listens on an address of its own.
fn listens(i: &Input) -> bool {
    matches!(i, Input::Zmq { .. } | Input::Edi { .. } | Input::Encoder { external_zmq: Some(_), .. })
}

/// What feeds one sub-channel, started.
fn make_input(mux: &str, s: &Subchannel, w: &mut Wiring) -> (Box<dyn SubInput>, SubRt) {
    let frame_len = s.bitrate as usize * 3;
    let group = group_of(s.kind);
    let stop = Arc::new(AtomicBool::new(false));
    let name = format!("{mux}/{}", s.id);
    let queued = |q: SharedQueue, stop: Arc<AtomicBool>| -> (Box<dyn SubInput>, SubRt) { (Box::new(QueueInput(q.clone())), SubRt { cfg: s.clone(), queue: Some(q), stop, packets: None }) };
    match &s.input {
        Input::Zmq { uri, buffer, prebuffer } => {
            let q = input::queue_of(buffer.unwrap_or(42) as usize, prebuffer.unwrap_or(21) as usize, group);
            if let Err(e) = input::spawn_zmq(uri, frame_len, q.clone(), stop.clone()) {
                w.problem(format!("{name}: ZeroMQ input {uri}: {e}"));
            }
            queued(q, stop)
        }
        Input::Encoder { external_zmq: Some(uri), .. } => {
            let q = input::queue_of(42, 21, group);
            if let Err(e) = input::spawn_zmq(uri, frame_len, q.clone(), stop.clone()) {
                w.problem(format!("{name}: ZeroMQ input {uri}: {e}"));
            }
            queued(q, stop)
        }
        Input::Encoder { output, external_zmq: None } => {
            // every sub-channel that takes an encoder output has its own queue
            let q = input::queue_of(42, 10, group);
            w.encoded.entry(output.clone()).or_default().push(q.clone());
            queued(q, stop)
        }
        Input::Take { take } => {
            // about 3 s of room, half of it filled before the first frame goes out
            let q = input::queue_of(125, 63, group);
            w.taken.entry(take.clone()).or_default().push(q.clone());
            queued(q, stop)
        }
        Input::Edi { uri } => {
            // an encoder that sends EDI (odr-audioenc -e) connects here
            let q = input::queue_of(125, 42, group);
            let qq = q.clone();
            let meter = Mutex::new(crate::meter::Meter::new(frame_len as u32 / 3));
            let sink: dabforge_exchange::Sink = Arc::new(move |frame, levels| {
                let (heard, unknown) = match levels {
                    Some(_) => (None, false),
                    None => {
                        let mut m = meter.lock();
                        (m.push(frame), m.unknown())
                    }
                };
                let mut g = qq.lock();
                crate::meter::note(&mut g, levels, heard, unknown);
                g.push(frame.to_vec());
            });
            if let Err(e) = retry_bind(|| dabforge_exchange::take::edi_listen(uri, Vec::new(), frame_len, sink.clone(), Default::default(), stop.clone())) {
                w.problem(format!("{name}: EDI input {uri}: {e}"));
            }
            queued(q, stop)
        }
        Input::Spi { address, packet_len, radiodns, doc } => {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::default();
            // a packet never runs over a frame of the sub-channel: no longer than fits one
            let packet_len = (*packet_len).min(dabforge_config::packet_len_for(s.bitrate));
            let mut carousel = dabforge_content::spi::Carousel::new(*address, usize::from(packet_len)).with_bitrate(s.bitrate);
            let (b, sp, doc, radiodns) = (buf.clone(), stop.clone(), doc.clone(), *radiodns);
            let guides = w.guides.clone();
            let thread_name = name.clone();
            let made = std::thread::Builder::new().name(format!("spi {name}")).spawn(move || {
                let name = thread_name;
                let mut sent = None;
                while !sp.load(Ordering::Relaxed) {
                    let guides_at = guides.changed.load(Ordering::Relaxed);
                    // made again every few minutes: a logo file may have changed
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    // what the stations publish for themselves, looked up again each time
                    let mut found = if radiodns { dabforge_content::radiodns::lookup(&doc) } else { Default::default() };
                    // and what partners' muxes say about the stations taken from them
                    found.extend(guides.found(&doc));
                    let built = carousel.build_with(&doc, &found, now);
                    if sent != Some(built.version) {
                        eprintln!("spi {name}: {} stations, {} logos, {} kB of packets, version {}", doc.services.len(), built.logos.len(), built.packets.len() / 1024, built.version);
                        sent = Some(built.version);
                        *b.lock() = built.packets;
                    }
                    for _ in 0..300 {
                        if sp.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_secs(1));
                        // sooner when the guide of a partner's mux brought something new
                        if guides.changed.load(Ordering::Relaxed) != guides_at {
                            break;
                        }
                    }
                }
            });
            if let Err(e) = made {
                w.problem(format!("{name}: {e}"));
            }
            let enhanced = s.kind == SubchannelKind::EnhancedPacket;
            (Box::new(PacketFileInput::from_source(dabforge_mux::packet::PacketSource::Shared(buf.clone()), enhanced)), SubRt { cfg: s.clone(), queue: None, stop, packets: Some(buf) })
        }
        Input::Journaline { title, feeds, refresh_s, address, packet_len } => {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::default();
            let mut j = dabforge_content::journaline::Journaline::new(
                title,
                feeds.iter().map(|f| (f.name.clone(), f.url.clone())).collect(),
                *address,
                usize::from((*packet_len).min(dabforge_config::packet_len_for(s.bitrate))),
            );
            let (b, sp, every) = (buf.clone(), stop.clone(), u64::from((*refresh_s).max(60)));
            let thread_name = name.clone();
            let made = std::thread::Builder::new().name(format!("journaline {name}")).spawn(move || {
                let name = thread_name;
                while !sp.load(Ordering::Relaxed) {
                    let data = j.build();
                    eprintln!("journaline {name}: {} bytes of packets", data.len());
                    if !data.is_empty() {
                        *b.lock() = data;
                    }
                    for _ in 0..every {
                        if sp.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            });
            if let Err(e) = made {
                w.problem(format!("{name}: {e}"));
            }
            let enhanced = s.kind == SubchannelKind::EnhancedPacket;
            (Box::new(PacketFileInput::from_source(dabforge_mux::packet::PacketSource::Shared(buf.clone()), enhanced)), SubRt { cfg: s.clone(), queue: None, stop, packets: Some(buf) })
        }
        Input::File { path, .. } => {
            let input: Box<dyn SubInput> = match s.kind {
                SubchannelKind::Packet => Box::new(PacketFileInput::new(path, false)),
                SubchannelKind::EnhancedPacket => Box::new(PacketFileInput::new(path, true)),
                _ => Box::new(FileInput::new(path)),
            };
            (input, SubRt { cfg: s.clone(), queue: None, stop, packets: None })
        }
    }
}

impl MuxRt {
    /// The announcements that run now (not those that are being sent as ended).
    pub fn announcing(&self) -> Vec<Announcing> {
        let now = Instant::now();
        self.announcements
            .lock()
            .iter()
            .filter(|x| x.ended_at.is_none() && x.until > now)
            .map(|x| Announcing {
                cluster: x.cluster,
                kind: dabforge_mux::plan::ann_name(x.flags).unwrap_or("?").into(),
                service: self.service_subch.iter().find(|(_, c)| *c == x.subch_id).map(|(s, _)| s.clone()).unwrap_or_default(),
                left_s: x.until.duration_since(now).as_secs_f32().ceil() as u64,
            })
            .collect()
    }
}

fn service_subch(m: &Mux) -> Vec<(String, u8)> {
    m.services
        .iter()
        .filter_map(|s| {
            let c = s.components.first()?;
            let sub = m.subchannels.iter().find(|x| x.id == c.subchannel)?;
            Some((s.id.clone(), sub.subch_id))
        })
        .collect()
}

/// Services that leave the list while they have no sound: off it until their sound is there.
fn awaited_of<'a>(services: impl Iterator<Item = &'a dabforge_config::Service>) -> BTreeSet<u32> {
    services.filter(|s| s.hide_when_silent_s.is_some()).map(|s| s.sid.0).collect()
}

/// What stays in the wiring of a sub-channel that plays on.
fn keep(sub: &SubRt, w: &mut Wiring) {
    let Some(q) = &sub.queue else { return };
    match &sub.cfg.input {
        Input::Encoder { output, external_zmq: None } => w.encoded.entry(output.clone()).or_default().push(q.clone()),
        Input::Take { take } => w.taken.entry(take.clone()).or_default().push(q.clone()),
        _ => {}
    }
}

/// Starts a mux: under ODR-DabMux when that is what it asks for (see `odr::wanted`), else with
/// DABforge's own multiplexer.
pub fn start(m: &Mux, w: &mut Wiring) -> anyhow::Result<MuxRt> {
    if let Some(program) = odr::wanted(m) {
        return odr::start(m, &program, w);
    }
    start_builtin(m, w)
}

fn start_builtin(m: &Mux, w: &mut Wiring) -> anyhow::Result<MuxRt> {
    let mut mux = Multiplexer::new(m).map_err(anyhow::Error::msg)?;
    let mut subs = Vec::new();
    for s in &m.subchannels {
        let (input, rt) = make_input(&m.id, s, w);
        mux.set_input(&s.id, input);
        subs.push(rt);
    }
    let mut outs = Vec::new();
    for o in &m.outputs {
        match open_output(o) {
            Ok(out) => outs.push((o.clone(), out)),
            Err(e) => w.problem(format!("mux {}: output {}: {e}", m.id, describe(o))),
        }
    }
    let outs = Arc::new(Mutex::new(outs));
    let stats = Arc::new(Mutex::new(MuxStats { id: m.id.clone(), engine: "builtin", ..Default::default() }));
    let announcements = mux.announcements.clone();
    let muted = Arc::new(AtomicBool::new(false));
    let hidden = mux.hidden.clone();
    let awaited = awaited_of(m.services.iter());
    *hidden.lock() = awaited.clone();
    let queues: Vec<(String, SharedQueue)> = subs.iter().filter_map(|s| Some((s.cfg.id.clone(), s.queue.clone()?))).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let (orders, inbox) = std::sync::mpsc::channel::<Order>();
    let change_s: Arc<std::sync::atomic::AtomicU32> = Arc::default();
    let (st, sp, mu, shared_outs, id, change_left) = (stats.clone(), stop.clone(), muted.clone(), outs.clone(), m.id.clone(), change_s.clone());
    let mut level_queues = queues.clone();
    std::thread::Builder::new().name(format!("mux-{id}")).spawn(move || {
        let start = Instant::now();
        let mut n: u64 = 0;
        let mut late = 0u64;
        let mut change_at: Option<u64> = None;
        while !sp.load(Ordering::Relaxed) {
            let due = start + Duration::from_millis(n * 24);
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            } else if now - due > Duration::from_millis(48) {
                late += 1;
            }
            // a changed config: one at a time, the next when receivers have followed the last
            if !mux.reconfiguring() {
                change_at = None;
                if let Ok(order) = inbox.try_recv() {
                    let res = mux.reconfigure(&order.mux, order.inputs);
                    if let Ok(c) = &res {
                        level_queues = order.queues;
                        change_at = (c.in_frames > 0).then(|| mux.frame + c.in_frames);
                    }
                    let _ = order.answer.send(res);
                }
            }
            change_left.store(change_at.map_or(0, |at| (at.saturating_sub(mux.frame) * 24).div_ceil(1000).max(1) as u32), Ordering::Relaxed);
            let held = mu.load(Ordering::Relaxed);
            {
                let eti_wanted = shared_outs.lock().iter().any(|(_, o)| !matches!(o, Out::Edi(_) | Out::Udp(_)));
                let frame = mux.frame;
                // one frame for every output: ETI built from the same CIF as EDI
                let (pkt, eti) = if eti_wanted {
                    let (p, e) = mux.next_both(unix_ms());
                    (p, Some(e))
                } else {
                    (mux.next_edi(unix_ms()), None)
                };
                // outputs opened since the frame was made get it from the next one
                let mut outs = shared_outs.lock();
                for (_, o) in outs.iter_mut().filter(|(_, o)| eti.is_some() || matches!(o, Out::Edi(_) | Out::Udp(_))) {
                    match o {
                        Out::Zmq(z) if held => z.reset(),
                        _ if held => {}
                        Out::Edi(s) => s.send(pkt.clone()),
                        Out::Udp(u) => u.send(&pkt),
                        Out::Eti(s) => s.send(eti.clone().unwrap_or_default()),
                        Out::Zmq(z) => z.send(frame, eti.as_deref().unwrap_or_default(), mux.last_tist),
                        Out::File(f) => {
                            let _ = std::io::Write::write_all(f, eti.as_deref().unwrap_or_default());
                        }
                    }
                }
            }
            n += 1;
            if n % 42 == 0 {
                let clients: Vec<ClientView> = shared_outs
                    .lock()
                    .iter()
                    .filter_map(|(cfg, o)| match (cfg, o) {
                        (Output::EdiTcp { listen }, Out::Edi(s)) => Some((format!("EDI {listen}"), s.clients())),
                        (Output::EtiTcp { listen }, Out::Eti(s)) => Some((format!("ETI {listen}"), s.clients())),
                        _ => None,
                    })
                    .flat_map(|(output, list)| {
                        list.into_iter().map(move |c: ClientInfo| ClientView {
                            addr: c.addr.to_string(),
                            output: output.clone(),
                            for_s: c.since.elapsed().as_secs(),
                            bytes: c.bytes.load(Ordering::Relaxed),
                        })
                    })
                    .collect();
                let mut g = st.lock();
                g.frames = mux.frame;
                g.late = late;
                g.change_in_s = change_at.map(|at| (at.saturating_sub(mux.frame) * 24).div_ceil(1000) as u32).filter(|s| *s > 0);
                g.subs = mux
                    .plan
                    .subs
                    .iter()
                    .zip(&mux.stats)
                    .map(|(p, s): (_, &SubStats)| SubView {
                        id: p.id.clone(),
                        subch_id: p.subch_id,
                        frames: s.frames,
                        underruns: s.underruns,
                        dropped: s.dropped,
                        buffered: s.buffered,
                        level: level_queues.iter().find(|(id, _)| *id == p.id).map(|(_, q)| q.lock().level).unwrap_or_default(),
                    })
                    .collect();
                g.clients = clients;
            }
        }
    })?;
    eprintln!("mux {}: running, {} sub-channels", m.id, m.subchannels.len());
    Ok(MuxRt {
        id: m.id.clone(),
        stats,
        announcements,
        service_subch: service_subch(m),
        muted,
        alarm: m.alarm,
        hidden,
        manual_off: Arc::new(Mutex::new(m.services.iter().filter(|s| !s.enabled).map(|s| s.sid.0).collect())),
        awaited: Arc::new(Mutex::new(awaited)),
        silent_since: Arc::default(),
        guard_sound: Arc::default(),
        queues,
        cfg: m.clone(),
        subs,
        outs,
        orders,
        change_s,
        stop,
        odr: None,
    })
}

fn describe(o: &Output) -> String {
    match o {
        Output::EdiTcp { listen } => format!("EDI on {listen}"),
        Output::EtiTcp { listen } => format!("ETI on {listen}"),
        Output::Zmq { bind, .. } => format!("ZeroMQ on {bind}"),
        Output::File { path } => format!("file {path}"),
        Output::EdiUdp { destination, .. } => format!("EDI to {destination}"),
    }
}

impl MuxRt {
    /// The mux goes off air.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for s in &self.subs {
            s.stop.store(true, Ordering::Relaxed);
        }
        self.outs.lock().clear();
        if let Some(o) = &self.odr {
            o.end();
        }
    }

    /// The config it runs.
    pub fn config(&self) -> &Mux {
        &self.cfg
    }

    /// Seconds until the change that receivers are being told about applies.
    pub fn changing(&self) -> Option<u32> {
        Some(self.change_s.load(Ordering::Relaxed)).filter(|s| *s > 0)
    }

    /// Moves the running mux to the config `m`. What is no longer needed ends `later` (when the
    /// receivers have followed); the lines say what happens on air.
    pub fn change(&self, m: &Mux, w: &mut Wiring, later: &mut Later, lines: &mut Vec<String>) -> MuxRt {
        if let Some(o) = &self.odr {
            return odr::change(self, o, m, w, later, lines);
        }
        if odr::wanted(m).is_some() {
            // ODR-DabMux makes it from now on
            self.stop();
            lines.push(format!("{}: made by ODR-DabMux now (a gap of about a second on every station)", m.label));
            return match start(m, w) {
                Ok(n) => n,
                Err(e) => {
                    w.problem(format!("mux {}: {e}", m.id));
                    self.clone()
                }
            };
        }
        let mut next = self.clone();
        if *m == self.cfg {
            for s in &self.subs {
                keep(s, w);
            }
            return next;
        }
        // outputs: those that go are closed first, their addresses are free for those that come
        {
            // the mux never waits for this: the list is held only to take out and to put in
            let closed: Vec<(Output, Out)> = {
                let mut outs = self.outs.lock();
                let (keep, closed) = std::mem::take(&mut *outs).into_iter().partition(|(o, _)| m.outputs.contains(o));
                *outs = keep;
                closed
            };
            let n_closed = closed.len();
            drop(closed);
            let have: Vec<Output> = self.outs.lock().iter().map(|(o, _)| o.clone()).collect();
            let mut opened = 0;
            for o in m.outputs.iter().filter(|o| !have.contains(o)) {
                match open_output(o) {
                    Ok(out) => {
                        self.outs.lock().push((o.clone(), out));
                        opened += 1;
                    }
                    Err(e) => w.problem(format!("mux {}: output {}: {e}", m.id, describe(o))),
                }
            }
            if n_closed + opened > 0 {
                let n = |k: usize, what: &str| format!("{k} output{} {what}", if k == 1 { "" } else { "s" });
                let what: Vec<String> = [(opened, "added"), (n_closed, "removed")].into_iter().filter(|(k, _)| *k > 0).map(|(k, w)| n(k, w)).collect();
                lines.push(format!("{}: {}; the other outputs send on.", m.label, what.join(", ")));
            }
        }
        let outputs_only = Mux { outputs: self.cfg.outputs.clone(), ..m.clone() } == self.cfg;
        // sub-channels: one that did not change keeps what feeds it
        let mut subs = Vec::new();
        let mut inputs: Vec<(String, Box<dyn SubInput>)> = Vec::new();
        let mut gone: Vec<SubRt> = Vec::new();
        for s in &m.subchannels {
            match self.subs.iter().find(|o| o.cfg.id == s.id) {
                Some(o) if o.cfg == *s => {
                    keep(o, w);
                    subs.push(o.clone());
                }
                old => {
                    if let Some(o) = old {
                        if listens(&o.cfg.input) {
                            // its address is needed by what follows it
                            o.stop.store(true, Ordering::Relaxed);
                        }
                        gone.push(o.clone());
                    }
                    let (input, rt) = make_input(&m.id, s, w);
                    inputs.push((s.id.clone(), input));
                    subs.push(rt);
                }
            }
        }
        gone.extend(self.subs.iter().filter(|o| !m.subchannels.iter().any(|s| s.id == o.cfg.id)).cloned());
        let queues: Vec<(String, SharedQueue)> = subs.iter().filter_map(|s| Some((s.cfg.id.clone(), s.queue.clone()?))).collect();
        let (answer, got) = std::sync::mpsc::channel();
        let sent = self.orders.send(Order { mux: m.clone(), inputs, queues: queues.clone(), answer });
        let res = match sent {
            Ok(()) => got.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| Err("the mux did not answer".into())),
            Err(_) => Err("the mux does not run".into()),
        };
        match res {
            Ok(c) => {
                later.after_frames(c.in_frames);
                if !outputs_only {
                    lines.extend(change_lines(&self.cfg, m, &c));
                }
                // stations that are new here: off the list until their sound is there
                let new = awaited_of(m.services.iter().filter(|s| !self.cfg.services.iter().any(|o| o.sid == s.sid)));
                self.awaited.lock().extend(new.iter().copied());
                self.hidden.lock().extend(new);
            }
            Err(e) => w.problem(format!("mux {}: {e}", m.id)),
        }
        // what fed the sub-channels that end: until they have ended
        for o in gone {
            later.push(move || o.stop.store(true, Ordering::Relaxed));
        }
        *self.manual_off.lock() = m.services.iter().filter(|s| !s.enabled).map(|s| s.sid.0).collect();
        next.cfg = m.clone();
        next.subs = subs;
        next.queues = queues;
        next.service_subch = service_subch(m);
        next.alarm = m.alarm;
        next
    }
}

/// What a change does on air, in words.
fn change_lines(old: &Mux, new: &Mux, c: &Change) -> Vec<String> {
    let name = |m: &Mux, sub: &str| -> String { m.services.iter().find(|s| s.components.iter().any(|x| x.subchannel == sub)).map(|s| s.label.clone()).unwrap_or_else(|| sub.to_string()) };
    let mux = &new.label;
    if c.in_frames == 0 {
        return vec![format!("{mux}: applied at once, every station plays on.")];
    }
    let secs = (c.in_frames * 24).div_ceil(1000);
    let list = |ids: Vec<&String>, m: &Mux| ids.into_iter().map(|id| name(m, id)).collect::<Vec<_>>().join(", ");
    let comes = list(c.begin.iter().filter(|id| !c.end.contains(id)).collect(), new);
    let goes = list(c.end.iter().filter(|id| !c.begin.contains(id)).collect(), old);
    let changes = list(c.begin.iter().filter(|id| c.end.contains(id)).collect(), new);
    let mut what = Vec::new();
    if !comes.is_empty() {
        what.push(format!("{comes} on"));
    }
    if !goes.is_empty() {
        what.push(format!("{goes} off"));
    }
    if !changes.is_empty() {
        what.push(format!("{changes} changed (a short gap there)"));
    }
    if what.is_empty() {
        what.push("the service list changed".into());
    }
    // the stations that are not touched
    let audio = |id: &String| new.subchannels.iter().any(|s| s.id == *id && matches!(s.kind, SubchannelKind::DabPlus | SubchannelKind::Dab));
    let stay = c.kept.iter().filter(|id| audio(id)).count();
    let rest = if c.repacked {
        "The free room was in pieces, so every station moves to a new place in the mux: a gap of about half a second on each.".to_string()
    } else if stay > 0 {
        format!("The other {stay} station{} play{} on without a gap.", if stay == 1 { "" } else { "s" }, if stay == 1 { "s" } else { "" })
    } else {
        String::new()
    };
    vec![format!("{mux}: in {secs} s {} (radios are told now). {rest}", what.join(", ")).trim_end().to_string()]
}

/// The silence guard of every mux that has one, once a second: output held after `stop_after_s`
/// of silence of the watched sources (all of them, or any one with `when = "any"`), released
/// after `start_after_s` of sound.
pub fn guard(cfg: &Config, muxes: &[MuxRt], sources: &[crate::encoders::SourceRt]) {
    use dabforge_config::GuardWhen;
    for m in cfg.muxes.iter().filter(|m| m.active) {
        let Some(rt) = muxes.iter().find(|r| r.id == m.id) else { continue };
        let Some(g) = m.silence_guard.as_ref() else {
            // no guard (any more): nothing holds the output
            if rt.muted.swap(false, Ordering::Relaxed) {
                rt.stats.lock().held = None;
                crate::events::log("guard", format!("{}: the guard is off, output on", m.id));
            }
            continue;
        };
        // sources without a known level take no part
        let known: Vec<_> = g.sources.iter().filter_map(|name| sources.iter().find(|s| &s.id == name)).map(|s| s.stats.lock().clone()).filter(|s| s.level_db.is_some()).collect();
        if known.is_empty() {
            continue;
        }
        let silent = |s: &crate::encoders::SourceStats| s.silent_s >= g.stop_after_s;
        let loud = |s: &crate::encoders::SourceStats| s.silent_s == 0;
        let (stop_now, sound_now) = match g.when {
            GuardWhen::All => (known.iter().all(silent), known.iter().any(loud)),
            GuardWhen::Any => (known.iter().any(silent), known.iter().all(loud)),
        };
        let sound = if sound_now { rt.guard_sound.load(Ordering::Relaxed) + 1 } else { 0 };
        rt.guard_sound.store(sound, Ordering::Relaxed);
        let held = rt.muted.load(Ordering::Relaxed);
        let names = g.sources.join(", ");
        if !held && stop_now {
            crate::events::log("guard", format!("{}: {names} silent for {} s, output held", m.id, g.stop_after_s));
            rt.muted.store(true, Ordering::Relaxed);
            let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            rt.stats.lock().held = Some(Held { since, sources: g.sources.clone(), start_after_s: g.start_after_s });
        } else if held && sound >= g.start_after_s {
            crate::events::log("guard", format!("{}: {names} has sound again, output on", m.id));
            rt.muted.store(false, Ordering::Relaxed);
            rt.stats.lock().held = None;
        }
    }
}

/// Seconds without audio of a service's input now (None: there is audio, or nothing is known).
fn no_audio(m: &Mux, svc: &dabforge_config::Service, rt: &MuxRt, sources: &[crate::encoders::SourceRt]) -> Option<u64> {
    let comp = svc.components.first()?;
    let sub = m.subchannels.iter().find(|s| s.id == comp.subchannel)?;
    match &sub.input {
        Input::Encoder { output, external_zmq: None } => {
            let src = output.split('/').next()?;
            let st = sources.iter().find(|s| s.id == src)?.stats.lock().clone();
            if !st.connected || st.level_db.is_none() {
                Some(u64::MAX / 2) // no stream at all
            } else if st.silent_s > 0 {
                Some(u64::from(st.silent_s))
            } else {
                None
            }
        }
        _ => {
            let q = rt.queues.iter().find(|(id, _)| *id == sub.id)?.1.lock();
            let since_frame = q.last_frame.map(|t| t.elapsed().as_secs());
            match since_frame {
                None => Some(u64::MAX / 2),
                Some(s) if s >= 2 => Some(s),
                // its sound is known (the encoder tells its levels, or it is heard as it comes
                // in): silence counts as no audio
                _ => match q.last_sound {
                    Some(t) => Some(t.elapsed().as_secs()).filter(|s| *s >= 2),
                    // there never was any: silent from its first frame on
                    None => q.first_frame.map(|t| t.elapsed().as_secs()),
                },
            }
        }
    }
}

/// Once a second: which services are on the service list (switched on, and with audio if they
/// hide when silent). What it knows of each service stays with the mux through a change of the
/// config: a station that was off the list for silence does not come back because of it.
pub fn watch(cfg: &Config, muxes: &[MuxRt], sources: &[crate::encoders::SourceRt]) {
    for m in cfg.muxes.iter().filter(|m| m.active) {
        let Some(rt) = muxes.iter().find(|r| r.id == m.id) else { continue };
        let off = rt.manual_off.lock().clone();
        let mut hidden = BTreeSet::new();
        let mut views = Vec::new();
        let mut since = rt.silent_since.lock();
        let mut awaited = rt.awaited.lock();
        since.retain(|sid, _| m.services.iter().any(|s| s.sid.0 == *sid));
        awaited.retain(|sid| m.services.iter().any(|s| s.sid.0 == *sid && s.hide_when_silent_s.is_some()));
        for svc in &m.services {
            let sid = svc.sid.0;
            let na = no_audio(m, svc, rt, sources);
            let silent_for = match na {
                Some(s) => {
                    let now = Instant::now();
                    // "no stream at all" counts from now
                    let back = if s >= u64::MAX / 4 { Duration::ZERO } else { Duration::from_secs(s.min(3600)) };
                    let t = *since.entry(sid).or_insert(now.checked_sub(back).unwrap_or(now));
                    Some(t.elapsed().as_secs())
                }
                None => {
                    since.remove(&sid);
                    awaited.remove(&sid);
                    None
                }
            };
            let auto = matches!((svc.hide_when_silent_s, silent_for), (Some(limit), Some(s)) if s >= u64::from(limit)) || awaited.contains(&sid);
            // a station of a partner that does not come (the link is down, or they changed
            // its bitrate to one that does not fit its sub-channel here): off the list at
            // once, so that radios do not tune to an empty sub-channel
            let no_feed = svc
                .components
                .first()
                .and_then(|c| m.subchannels.iter().find(|x| x.id == c.subchannel))
                .filter(|sub| matches!(sub.input, Input::Take { .. }))
                .and_then(|sub| rt.queues.iter().find(|(id, _)| *id == sub.id))
                .is_some_and(|(_, q)| q.lock().last_frame.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)));
            let reason = if off.contains(&sid) {
                Some("off".to_string())
            } else if no_feed {
                Some("nothing comes from the partner".to_string())
            } else if auto {
                Some("no audio".to_string())
            } else {
                None
            };
            if reason.is_some() {
                hidden.insert(sid);
            }
            views.push(ServiceView {
                id: svc.id.clone(),
                sid,
                label: svc.label.clone(),
                enabled: !off.contains(&sid),
                signalled: reason.is_none(),
                reason,
                no_audio_s: silent_for,
                hide_when_silent_s: svc.hide_when_silent_s,
            });
        }
        drop((since, awaited));
        {
            let mut h = rt.hidden.lock();
            if *h != hidden {
                let added: Vec<_> = hidden.difference(&h).copied().collect();
                let back: Vec<_> = h.difference(&hidden).copied().collect();
                for sid in added {
                    crate::events::log("service", format!("{}: {sid:X} off the service list", m.id));
                }
                for sid in back {
                    crate::events::log("service", format!("{}: {sid:X} back on the service list", m.id));
                }
                *h = hidden;
            }
        }
        rt.stats.lock().services = views;
    }
}
