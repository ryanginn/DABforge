//! Encoders inside DABforge: per source one audio chain (stream, delay, levels), every 120 ms one
//! superframe for each of its outputs, all from the same samples (outputs in lock-step), handed to the
//! mux sub-channels that take them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dabforge_audio::{Playout, SharedRing};
use dabforge_config::{Codec, Config, NowPlaying};
use dabforge_fdk::{Profile, Settings};
use parking_lot::Mutex;
use serde::Serialize;

use crate::outputs::OutputRt;
use crate::runtime::Fanout;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStats {
    pub id: String,
    pub connected: bool,
    pub url: String,
    pub codec: String,
    pub error: Option<String>,
    pub fill_ms: u64,
    pub level_db: Option<f32>,
    pub peak_db: Option<f32>,
    pub silent_s: u32,
    pub noise_s: u32,
    pub lufs_m: Option<f32>,
    pub lufs_s: Option<f32>,
    pub lufs_i: Option<f32>,
    pub true_peak_db: Option<f32>,
    /// slow loudness normalisation: its state ("off", "learning", "moving", "at_target",
    /// "at_limit", "no_headroom"), the loudness of its window (LUFS), its gain now (dB), its target
    pub auto_state: String,
    pub lufs_window: Option<f32>,
    pub auto_gain_db: f32,
    pub auto_target_lufs: Option<f32>,
    pub title: Option<String>,
    pub superframes: u64,
    pub reconnects: u64,
    /// the delay behind the live edge that is kept, and how often it ran dry
    pub delay_ms: u64,
    pub underruns: u64,
    /// times the sound jumped ahead to the delay (the burst of a new connection, a stall)
    pub skips: u64,
    /// which backup plays and why, while one does ("backup 1: the main stream silent for 20 s")
    pub backup: Option<String>,
    /// the main stream and the backups, in order
    pub inputs: Vec<InputView>,
}

/// One input of a source as the panel shows it.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputView {
    pub url: String,
    pub playing: bool,
    /// the last thing seen of it while another one played, and when (unix seconds)
    pub note: Option<String>,
    pub at: u64,
}

#[derive(Clone)]
pub struct SourceRt {
    pub id: String,
    pub stats: Arc<Mutex<SourceStats>>,
    /// what its sound comes from: the streams, the delay
    chain: (Vec<String>, Option<u32>, bool),
    outs: Vec<OutRt>,
    /// where the titles of the stream go (when they are the station's "now playing")
    icy: Arc<Mutex<Option<dabforge_content::PushSlot>>>,
    /// what the loudness normalisation is told (read by the source's thread: no restart)
    loudness: Arc<Mutex<dabforge_audio::loudness::Settings>>,
    orders: std::sync::mpsc::Sender<Order>,
    stop: Arc<AtomicBool>,
}

/// The loudness normalisation of a source as the config says.
fn loudness_of(cfg: &Config, src: &dabforge_config::Source) -> dabforge_audio::loudness::Settings {
    let l = cfg.loudness.clone().unwrap_or_default();
    // the fixed volume of its outputs comes after: the target is the loudness on air
    let fixed_db = src.outputs.first().and_then(|o| o.gain_db).unwrap_or(0.0);
    dabforge_audio::loudness::Settings { on: src.loudness_auto, target_lufs: l.target_lufs, max_db: l.max_db, rate_db_per_min: l.rate_db_per_min, window_s: l.window_s, fixed_db }
}

impl SourceRt {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// One encoder of a source that runs.
#[derive(Clone)]
struct OutRt {
    id: String,
    /// its own number: an encoder that follows another of the same output is not mixed up with it
    uid: u64,
    made_of: OutKey,
}

/// What an encoder was made with.
#[derive(Clone, PartialEq)]
struct OutKey {
    codec: Codec,
    bitrate: u32,
    bandwidth_hz: Option<u32>,
    gain_db: Option<f32>,
    sample_rate: Option<u32>,
    mp2_psy: Option<u8>,
    mp2_mode: Option<dabforge_config::Mp2Mode>,
    /// which PAD encoder it reads (0: none)
    pad: usize,
}

/// An encoder of DAB+ (fdk-aac, superframes of 120 ms) or of DAB (MP2, frames of 24 ms; five of
/// them are given out at once, as the DAB+ one does, so that both go the same way).
enum Encoder {
    Aac(dabforge_fdk::Encoder),
    Mp2 {
        enc: dabforge_mp2::Encoder,
        /// what came out and is not given out yet
        pending: Vec<u8>,
    },
}

impl Encoder {
    /// Samples (stereo, interleaved) it takes at a time.
    fn per_call(&self) -> usize {
        match self {
            Self::Aac(e) => e.frame_length * e.channels,
            Self::Mp2 { .. } => dabforge_mp2::FRAME_SAMPLES * 2,
        }
    }

    fn frame_bytes(&self) -> usize {
        match self {
            Self::Aac(e) => e.frame_bytes(),
            Self::Mp2 { enc, .. } => enc.frame_bytes(),
        }
    }

    /// Sound and its PAD in; out, now and then, five frames of the sub-channel.
    fn encode(&mut self, pcm: &[i16], pad: &[u8]) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Aac(e) => e.encode(pcm, pad),
            Self::Mp2 { enc, pending } => {
                pending.extend(enc.encode(pcm, pad)?);
                // the library gives its frames out in lumps: all that is there goes, five at a
                // time, or the frames fall behind the clock for good
                let five = 5 * enc.frame_bytes();
                let whole = pending.len() / five * five;
                Ok((whole > 0).then(|| pending.drain(..whole).collect()))
            }
        }
    }
}

struct EncOut {
    uid: u64,
    id: String,
    enc: Encoder,
    /// the sub-channels that take it
    queues: Fanout,
    /// the partners that take it
    feed: dabforge_exchange::Feed,
    pad: Option<Arc<Mutex<dabforge_pad::PadEncoder>>>,
    gain: f32,
    /// DAB+ at 32 kHz: the sound (48 kHz) brought to it
    resample: Option<magicdab_codecs::resample::Resampler>,
    /// samples (interleaved stereo) not encoded yet: a resampler gives a few more or less each time
    carry: Vec<i16>,
}

enum Order {
    Add(Box<EncOut>),
    Remove(u64),
}

/// SUPERFRAME_SAMPLES stereo frames are 120 ms at 48 kHz.
const SUPERFRAME_FRAMES: usize = 5760;

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn make(src: &str, o: &dabforge_config::EncoderOutput, fanouts: &HashMap<String, Fanout>, feeds: &HashMap<String, dabforge_exchange::Feed>, outputs: &[OutputRt]) -> Result<(EncOut, OutRt), String> {
    let key = format!("{src}/{}", o.id);
    let profile = match o.codec {
        Codec::AacLc => Profile::AacLc,
        Codec::HeAacV1 => Profile::HeAacV1,
        Codec::HeAacV2 => Profile::HeAacV2,
        _ => Profile::for_bitrate(o.bitrate, 2),
    };
    let enc = if o.codec == Codec::Mp2 {
        let program = std::env::current_exe().map_err(|e| format!("source {src} output {}: {e}", o.id))?;
        let pad_len = outputs.iter().find(|r| r.source == src && r.output == o.id).map_or(0, |_| usize::from(o.pad_len));
        let (psy, mode) = (o.mp2_psy.unwrap_or(1), o.mp2_mode.unwrap_or_default().letter());
        Encoder::Mp2 { enc: dabforge_mp2::Encoder::new(&program, o.bitrate, pad_len, psy, mode).map_err(|e| format!("source {src} output {}: {e}", o.id))?, pending: Vec::new() }
    } else {
        Encoder::Aac(
            dabforge_fdk::Encoder::new(&Settings { bitrate_kbps: o.bitrate, sample_rate: aac_rate(o), channels: 2, profile, afterburner: true, bandwidth: o.bandwidth_hz })
                .map_err(|e| format!("source {src} output {}: {e}", o.id))?,
        )
    };
    let pad = outputs.iter().find(|r| r.source == src && r.output == o.id).map(|r| r.pad.clone());
    let uid = NEXT_UID.fetch_add(1, Ordering::Relaxed);
    let rt = OutRt { id: o.id.clone(), uid, made_of: key_of(src, o, outputs) };
    Ok((
        EncOut {
            uid,
            id: o.id.clone(),
            enc,
            queues: fanouts.get(&key).cloned().unwrap_or_default(),
            feed: feeds.get(&key).cloned().unwrap_or_default(),
            pad,
            gain: o.gain_db.map(|g| 10f32.powf(g / 20.0)).unwrap_or(1.0),
            resample: (o.codec != Codec::Mp2 && aac_rate(o) != 48_000).then(|| magicdab_codecs::resample::Resampler::new(48_000, aac_rate(o))),
            carry: Vec::new(),
        },
        rt,
    ))
}

/// The sample rate DAB+ is encoded at: 32 kHz when asked, else 48 kHz.
fn aac_rate(o: &dabforge_config::EncoderOutput) -> u32 {
    if o.sample_rate == Some(32_000) {
        32_000
    } else {
        48_000
    }
}

fn key_of(src: &str, o: &dabforge_config::EncoderOutput, outputs: &[OutputRt]) -> OutKey {
    let pad = outputs.iter().find(|r| r.source == src && r.output == o.id).map_or(0, |r| Arc::as_ptr(&r.pad) as usize);
    OutKey { codec: o.codec, bitrate: o.bitrate, bandwidth_hz: o.bandwidth_hz, gain_db: o.gain_db, sample_rate: o.sample_rate, mp2_psy: o.mp2_psy, mp2_mode: o.mp2_mode, pad }
}

/// The encoders of every source whose outputs are taken (by a mux run here or by a partner).
/// A source `prev` has with the same streams goes on: encoders are added to it and taken from it
/// while it runs, those that stay are not touched.
#[allow(clippy::too_many_arguments)]
pub fn start(
    cfg: &Config,
    fanouts: &HashMap<String, Fanout>,
    feeds: &HashMap<String, dabforge_exchange::Feed>,
    outputs: &[OutputRt],
    prev: &[SourceRt],
    w: &mut crate::runtime::Wiring,
    later: &mut crate::runtime::Later,
    lines: &mut Vec<String>,
) -> Vec<SourceRt> {
    let mut out: Vec<SourceRt> = Vec::new();
    for src in &cfg.sources {
        let wanted: Vec<&dabforge_config::EncoderOutput> = src.outputs.iter().filter(|o| fanouts.contains_key(&format!("{}/{}", src.id, o.id))).collect();
        if wanted.is_empty() {
            continue;
        }
        let chain = (src.inputs.clone(), src.delay_ms, src.retime);
        let icy_slot = matches!(src.now_playing, Some(NowPlaying::Icy)).then(|| outputs.iter().find(|r| r.source == src.id).map(|r| r.push.clone())).flatten();
        let old = prev.iter().find(|p| p.id == src.id);
        if let Some(p) = old.filter(|p| p.chain == chain) {
            // the same sound: its encoders stay, others come and go beside them
            let mut outs = Vec::new();
            let mut again = Vec::new();
            for o in &wanted {
                let key = key_of(&src.id, o, outputs);
                if let Some(x) = p.outs.iter().find(|x| x.id == o.id && x.made_of == key) {
                    outs.push(x.clone());
                    continue;
                }
                // one that follows an encoder of the same output: that one goes now
                if let Some(x) = p.outs.iter().find(|x| x.id == o.id) {
                    let _ = p.orders.send(Order::Remove(x.uid));
                    again.push(o.id.clone());
                }
                match make(&src.id, o, fanouts, feeds, outputs) {
                    Ok((enc, rt)) => {
                        let _ = p.orders.send(Order::Add(Box::new(enc)));
                        outs.push(rt);
                    }
                    Err(e) => w.problem(e),
                }
            }
            for x in p.outs.iter().filter(|x| !wanted.iter().any(|o| o.id == x.id)) {
                let (tx, uid) = (p.orders.clone(), x.uid);
                later.push(move || {
                    let _ = tx.send(Order::Remove(uid));
                });
            }
            if !again.is_empty() {
                lines.push(format!("{}: the encoder of {} starts anew (a short gap)", src.id, again.join(", ")));
            }
            *p.icy.lock() = icy_slot;
            *p.loudness.lock() = loudness_of(cfg, src);
            out.push(SourceRt { outs, ..p.clone() });
            continue;
        }
        if let Some(p) = old {
            p.stop();
            lines.push(format!("{}: its stream or delay changed, it starts anew (a gap of a few seconds)", src.id));
        }
        let mut encs = Vec::new();
        let mut outs = Vec::new();
        for o in &wanted {
            match make(&src.id, o, fanouts, feeds, outputs) {
                Ok((enc, rt)) => {
                    encs.push(enc);
                    outs.push(rt);
                }
                Err(e) => w.problem(e),
            }
        }
        if encs.is_empty() {
            continue;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ring: SharedRing = Arc::default();
        let urls: Vec<String> = src.inputs.iter().map(|u| dabforge_config::hide_logins(u)).collect();
        if let Err(e) = dabforge_audio::spawn_input(src.inputs.clone(), ring.clone(), stop.clone(), 60_000) {
            w.problem(format!("source {}: {e}", src.id));
            continue;
        }
        let mut playout = Playout::new(ring.clone(), u64::from(src.delay_ms.unwrap_or(5000)));
        let loudness = Arc::new(Mutex::new(loudness_of(cfg, src)));
        playout.auto.set(*loudness.lock());
        let icy = Arc::new(Mutex::new(icy_slot));
        let n_encs = encs.len();
        let stats = Arc::new(Mutex::new(SourceStats { id: src.id.clone(), ..Default::default() }));
        let (orders, inbox) = std::sync::mpsc::channel::<Order>();
        let (st, sp, id, icy_to, loud) = (stats.clone(), stop.clone(), src.id.clone(), icy.clone(), loudness.clone());
        let made = std::thread::Builder::new().name(format!("enc-{id}")).spawn(move || {
            let start = Instant::now();
            let mut n: u64 = 0;
            let mut superframes = 0u64;
            let mut last_title: Option<String> = None;
            while !sp.load(Ordering::Relaxed) {
                let due = start + Duration::from_millis(n * 120);
                let now = Instant::now();
                if due > now {
                    std::thread::sleep(due - now);
                }
                n += 1;
                while let Ok(order) = inbox.try_recv() {
                    match order {
                        Order::Add(e) => encs.push(*e),
                        Order::Remove(uid) => encs.retain(|e| e.uid != uid),
                    }
                }
                let (pcm, title) = playout.take(SUPERFRAME_FRAMES);
                if let Some(t) = &title {
                    if let Some(slot) = icy_to.lock().as_ref() {
                        *slot.lock() = Some(dabforge_content::Item::from_line(t));
                    }
                    last_title = Some(t.clone());
                }
                for e in encs.iter_mut() {
                    let samples: Vec<i16> = if e.gain == 1.0 { pcm.clone() } else { pcm.iter().map(|&s| (f32::from(s) * e.gain).clamp(-32768.0, 32767.0) as i16).collect() };
                    let per_call = e.enc.per_call();
                    // at its own rate, after what was left over last time
                    match e.resample.as_mut() {
                        Some(r) => {
                            let input: Vec<f32> = samples.iter().map(|&s| f32::from(s)).collect();
                            let mut out = Vec::with_capacity(input.len());
                            r.process(&input, &mut out);
                            e.carry.extend(out.iter().map(|&s| s.round().clamp(-32768.0, 32767.0) as i16));
                        }
                        None => e.carry.extend_from_slice(&samples),
                    }
                    let whole = e.carry.len() / per_call * per_call;
                    let ready: Vec<i16> = e.carry.drain(..whole).collect();
                    // what came out in this round: a DAB+ superframe, or MP2 frames five at a time
                    let mut sf_out: Option<Vec<u8>> = None;
                    for chunk in ready.chunks(per_call) {
                        let pad_bytes = match &e.pad {
                            Some(p) => {
                                let full = p.lock().next_pad(Instant::now());
                                let used = usize::from(*full.last().unwrap_or(&0));
                                let len = full.len() - 1;
                                full[len.saturating_sub(used)..len].to_vec()
                            }
                            None => Vec::new(),
                        };
                        match e.enc.encode(chunk, &pad_bytes) {
                            Ok(Some(sf)) => sf_out.get_or_insert_with(Vec::new).extend(sf),
                            Ok(None) => {}
                            Err(err) => eprintln!("source {id} output {}: {err}", e.id),
                        }
                    }
                    if let Some(sf) = sf_out {
                        let fb = e.enc.frame_bytes();
                        for q in e.queues.lock().iter() {
                            let mut g = q.lock();
                            for f in sf.chunks(fb) {
                                g.push(f.to_vec());
                            }
                        }
                        if e.feed.taken() {
                            // the peaks of this superframe, left and right
                            let peak = |from: usize| samples.iter().skip(from).step_by(2).map(|s| s.unsigned_abs()).max().unwrap_or(0).min(32767) as i16;
                            e.feed.push(&sf, fb, (peak(0), peak(1)));
                        }
                        superframes += 1;
                    }
                }
                if n % 8 == 0 {
                    let want = *loud.lock();
                    if playout.auto.settings() != want {
                        playout.auto.set(want);
                    }
                    let mut r = ring.lock();
                    for line in r.news.drain(..) {
                        crate::events::log("input", format!("{id}: {line}"));
                    }
                    let mut s = st.lock();
                    s.inputs = urls
                        .iter()
                        .enumerate()
                        .map(|(i, url)| {
                            let k = r.inputs.get(i).cloned().unwrap_or_default();
                            InputView { url: url.clone(), playing: i == r.input && r.connected, note: k.note, at: k.at }
                        })
                        .collect();
                    s.backup = (r.input > 0).then(|| format!("backup {}{}", r.input, r.backup_why.as_deref().map(|w| format!(": {w}")).unwrap_or_default()));
                    s.connected = r.connected;
                    // what is shown names the address without the login in it
                    s.url = dabforge_config::hide_logins(&r.url);
                    s.codec = r.codec.clone();
                    s.error = r.error.as_deref().map(dabforge_config::hide_logins);
                    s.fill_ms = r.fill_ms();
                    s.reconnects = r.reconnects;
                    s.delay_ms = playout.delay_ms;
                    s.underruns = playout.underruns;
                    s.skips = playout.skips;
                    drop(r);
                    s.level_db = playout.level_db;
                    s.peak_db = playout.peak_db;
                    s.silent_s = playout.silent_s;
                    s.noise_s = playout.noise_s;
                    s.lufs_m = playout.lufs_m;
                    s.lufs_s = playout.lufs_s;
                    s.lufs_i = playout.lufs_i;
                    s.true_peak_db = playout.true_peak_db;
                    s.auto_state = playout.auto.state.as_str().to_string();
                    s.lufs_window = playout.auto.window_lufs;
                    s.auto_gain_db = playout.auto.gain_db;
                    s.auto_target_lufs = playout.auto.settings().on.then_some(playout.auto.settings().target_lufs);
                    s.superframes = superframes;
                    s.title = last_title.clone();
                }
            }
        });
        if let Err(e) = made {
            w.problem(format!("source {}: {e}", src.id));
            stop.store(true, Ordering::Relaxed);
            continue;
        }
        eprintln!("source {}: {n_encs} encoder output(s)", src.id);
        out.push(SourceRt { id: src.id.clone(), stats, chain, outs, icy, loudness, orders, stop });
    }
    // sources nothing takes any more: until the stations that go have gone
    for p in prev {
        if !out.iter().any(|s| s.id == p.id) {
            let p = p.clone();
            later.push(move || p.stop());
        }
    }
    out
}
