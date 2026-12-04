//! DAB multiplexer: builds the FIC from the config, takes 24 ms of every sub-channel from its input
//! and produces EDI / ETI frames.

pub mod fic;
pub mod fig;
pub mod framing;
pub mod input;
pub mod output;
pub mod packet;
pub mod pft;
pub mod plan;
mod rs;

use dabforge_config::Mux;

pub use plan::{plan, plan_after, Plan};

/// Source of sub-channel data, 24 ms at a time.
pub trait SubInput: Send {
    /// Exactly `len` bytes for the next CIF; None when nothing is ready (the mux sends padding then).
    fn frame(&mut self, len: usize) -> Option<Vec<u8>>;
    /// For stats: frames queued.
    fn buffered(&self) -> usize {
        0
    }
    /// For stats: frames thrown away because the queue was full (the sender is faster than the mux).
    fn dropped(&self) -> u64 {
        0
    }
}

#[derive(Debug, Clone, Default)]
pub struct SubStats {
    pub frames: u64,
    pub underruns: u64,
    pub buffered: usize,
    pub dropped: u64,
}

/// An announcement switched on from outside (API, playout, the web UI): one type in one cluster.
/// It ends by itself after `until`, or earlier when it is stopped.
#[derive(Debug, Clone)]
pub struct Announcement {
    pub cluster: u8,
    /// the flag of its type (one bit)
    pub flags: u16,
    pub subch_id: u8,
    pub until: std::time::Instant,
    /// sent as ended for a few seconds after it ends
    pub ended_at: Option<std::time::Instant>,
}

/// Seconds an ended announcement is still sent as ended, for receivers to go back.
const ENDED_S: u64 = 3;

/// What goes on air for the announcements now: one switch per cluster, the flags of all its types
/// that run, on the sub-channel of the one started last. A cluster whose types have all ended is
/// sent with no flags for a few seconds. Announcements past their time end here.
pub fn switches(list: &mut Vec<Announcement>, now: std::time::Instant) -> Vec<fig::Switch> {
    for x in list.iter_mut() {
        if x.ended_at.is_none() && now >= x.until {
            x.ended_at = Some(now);
        }
    }
    list.retain(|x| x.ended_at.is_none_or(|t| now.duration_since(t).as_secs() < ENDED_S));
    let mut out: Vec<fig::Switch> = Vec::new();
    for x in list.iter() {
        let on = x.ended_at.is_none();
        match out.iter_mut().find(|s| s.cluster == x.cluster) {
            Some(s) => {
                // the list is in the order they started: the last one gives the sub-channel
                if on {
                    s.flags |= x.flags;
                    s.subch_id = x.subch_id;
                }
            }
            None => out.push(fig::Switch { cluster: x.cluster, flags: if on { x.flags } else { 0 }, subch_id: x.subch_id, new: true }),
        }
    }
    out
}

/// Timestamps of the frames (ODR's MuxTime): whole seconds and the 24 ms steps within them.
struct Tist {
    unix_s: i64,
    ms: u32,
}

impl Tist {
    fn start(offset_ms: i32) -> Tist {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let t = now.as_millis() as i64 + i64::from(offset_ms);
        let ms = ((t.rem_euclid(1000) as f64 / 24.0).round() as u32) * 24;
        let mut s = Tist { unix_s: t.div_euclid(1000), ms: 0 };
        while s.ms + 24 <= ms {
            s.step();
        }
        s
    }

    fn step(&mut self) {
        self.ms += 24;
        if self.ms >= 1000 {
            self.ms -= 1000;
            self.unix_s += 1;
        }
    }

    /// (UTCO, EDI seconds since 2000-01-01, TSTA in 1/16384000 s)
    fn value(&self, tai_utc: i32) -> (u8, u32, u32) {
        let utco = tai_utc - 32;
        let secs = self.unix_s - 946_684_800 + i64::from(utco);
        (utco as u8, secs as u32, (self.ms * 16384) % 0xFA_0000)
    }
}

/// Frames for which a reconfiguration is announced before it applies (just under six seconds).
const ANNOUNCE: u64 = 244;
/// Frames before the change at which the sub-channels that end leave the frames: what the time
/// interleaver still holds of them is transmitted before their capacity is used anew.
const LEAVE: u64 = 15;

/// One sub-channel in a frame.
pub struct StreamOut {
    pub subch_id: u8,
    /// start address (CU)
    pub sad: u16,
    pub tpl: u8,
    pub data: Vec<u8>,
}

/// What a reconfiguration does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    /// frames until it applies (0: it applied at once, nothing a receiver has to follow changed)
    pub in_frames: u64,
    /// sub-channels that play on where they are
    pub kept: Vec<String>,
    /// sub-channels that begin (new, or changed: those have a gap)
    pub begin: Vec<String>,
    /// sub-channels that end
    pub end: Vec<String>,
    /// the free room was in pieces too small: every sub-channel moved
    pub repacked: bool,
}

struct Pending {
    plan: Plan,
    view: Plan,
    /// the frame at which the next configuration applies
    at: u64,
    flags: u8,
    /// inputs of the sub-channels that begin or get another one, by id
    inputs: Vec<(String, Box<dyn SubInput>)>,
    /// sub-channels of the current plan that end
    leaving: Vec<bool>,
    tist: (bool, Option<i32>),
    tai_utc: i32,
}

pub struct Multiplexer {
    pub plan: Plan,
    tist: Option<Tist>,
    tist_cfg: (bool, Option<i32>),
    /// TAI - UTC in seconds, for the EDI seconds of the time stamps
    tai_utc: i32,
    /// TIST of the frame made last: (UTCO, EDI seconds, TSTA)
    pub last_tist: Option<(u8, u32, u32)>,
    /// SIds taken off the service list now (switched off, or no audio)
    pub hidden: std::sync::Arc<parking_lot::Mutex<std::collections::BTreeSet<u32>>>,
    view: Plan,
    view_of: std::collections::BTreeSet<u32>,
    pub announcements: std::sync::Arc<parking_lot::Mutex<Vec<Announcement>>>,
    fic: fic::Fic,
    pub frame: u64,
    seq: u16,
    inputs: Vec<Option<Box<dyn SubInput>>>,
    pub stats: Vec<SubStats>,
    pending: Option<Pending>,
}

/// A plan without the services in `hidden` (their sub-channels stay as they are).
fn view_of(plan: &Plan, hidden: &std::collections::BTreeSet<u32>) -> Plan {
    let mut v = plan.clone();
    v.services.retain(|s| !hidden.contains(&s.sid));
    v.linkage.retain(|l| !hidden.contains(&l.key_sid));
    v.ann_support.retain(|(sid, _, _)| !hidden.contains(sid));
    v.oe.retain(|(sid, _, _)| !hidden.contains(sid));
    v
}

impl Multiplexer {
    pub fn new(m: &Mux) -> Result<Self, String> {
        let plan = plan(m)?;
        let n = plan.subs.len();
        Ok(Self {
            tist: m.tist.then(|| Tist::start(m.tist_offset_ms.unwrap_or(0))),
            tist_cfg: (m.tist, m.tist_offset_ms),
            tai_utc: m.tai_utc_s.unwrap_or(dabforge_config::TAI_UTC_S),
            last_tist: None,
            view: plan.clone(),
            view_of: Default::default(),
            hidden: Default::default(),
            plan,
            announcements: Default::default(),
            fic: fic::Fic::new(),
            frame: 0,
            seq: 0,
            inputs: (0..n).map(|_| None).collect(),
            stats: vec![SubStats::default(); n],
            pending: None,
        })
    }

    pub fn set_input(&mut self, sub_id: &str, input: Box<dyn SubInput>) -> bool {
        match self.plan.subs.iter().position(|s| s.id == sub_id) {
            Some(i) => {
                self.inputs[i] = Some(input);
                true
            }
            None => false,
        }
    }

    /// Whether a reconfiguration is announced and has not applied yet (another one waits for it).
    pub fn reconfiguring(&self) -> bool {
        self.pending.is_some()
    }

    /// Moves to the config `m` while running (EN 300 401 clause 6.5). `inputs`: those of the
    /// sub-channels that begin, and of those that stay and get another input, by id.
    ///
    /// A sub-channel that did not change stays where it is with its input: its service plays on.
    /// When only what receivers need not follow frame by frame changes (names, programme types,
    /// linking), it applies at once. Otherwise it is announced in the FIC for just under six
    /// seconds (FIG 0/0 change flags and occurrence change, the next configuration with the C/N
    /// flag set), the sub-channels that end leave the frames 15 frames before, and at the
    /// announced CIF count the next configuration is the current one.
    pub fn reconfigure(&mut self, m: &Mux, inputs: Vec<(String, Box<dyn SubInput>)>) -> Result<Change, String> {
        if self.pending.is_some() {
            return Err("a reconfiguration is under way".into());
        }
        let (next, repacked) = plan::plan_after(m, Some(&self.plan))?;
        let stays = |o: &plan::PlanSub| next.subs.iter().any(|n| n.same_shape(o) && n.start == o.start);
        let leaving: Vec<bool> = self.plan.subs.iter().map(|o| !stays(o)).collect();
        let mut change = Change { repacked, ..Default::default() };
        for (o, gone) in self.plan.subs.iter().zip(&leaving) {
            if *gone {
                change.end.push(o.id.clone());
            } else {
                change.kept.push(o.id.clone());
            }
        }
        change.begin = next.subs.iter().filter(|n| !change.kept.contains(&n.id)).map(|n| n.id.clone()).collect();
        let sorted = |mut f: Vec<Vec<u8>>| {
            f.sort();
            f.concat()
        };
        let subs_change = sorted(fig::fig0_1(&self.plan)) != sorted(fig::fig0_1(&next));
        let services_change = [fig::fig0_2(&self.plan), fig::fig0_3(&self.plan), fig::fig0_8(&self.plan)].concat() != [fig::fig0_2(&next), fig::fig0_3(&next), fig::fig0_8(&next)].concat();
        let mut flags = u8::from(subs_change) | (u8::from(services_change) << 1);
        if flags == 0 && !(change.end.is_empty() && change.begin.is_empty()) {
            // sub-channels change in a way the FIC does not show (another kind of data)
            flags = 1;
        }
        let hidden = self.hidden.lock().clone();
        let mut p =
            Pending { view: view_of(&next, &hidden), plan: next, at: self.frame, flags, inputs, leaving, tist: (m.tist, m.tist_offset_ms), tai_utc: m.tai_utc_s.unwrap_or(dabforge_config::TAI_UTC_S) };
        if flags == 0 {
            self.pending = Some(p);
            self.apply_pending();
            return Ok(change);
        }
        // at the first frame of a transmission frame, announced in fewer than 250 frames: the
        // lower part of the CIF count says when
        p.at = (self.frame + ANNOUNCE).div_ceil(4) * 4;
        change.in_frames = p.at - self.frame;
        self.pending = Some(p);
        Ok(change)
    }

    fn apply_pending(&mut self) {
        let Some(mut p) = self.pending.take() else { return };
        // id, the input that goes on, what it counted so far
        type Kept = (String, Option<Box<dyn SubInput>>, SubStats);
        // every input goes on, also of a sub-channel that only moves to another place (the room
        // was packed anew): it left the frames before the change, its input did not end; one
        // that changed gets the new input it came with, one that ended is dropped below
        let mut old_inputs: Vec<Kept> = Vec::new();
        for (i, s) in self.plan.subs.iter().enumerate() {
            old_inputs.push((s.id.clone(), self.inputs[i].take(), self.stats[i].clone()));
        }
        let mut inputs = Vec::with_capacity(p.plan.subs.len());
        let mut stats = Vec::with_capacity(p.plan.subs.len());
        for s in &p.plan.subs {
            let kept = old_inputs.iter().position(|(id, _, _)| *id == s.id).map(|i| old_inputs.swap_remove(i));
            let new = p.inputs.iter().position(|(id, _)| *id == s.id).map(|i| p.inputs.swap_remove(i).1);
            match (kept, new) {
                (Some((_, old, st)), new) => {
                    inputs.push(new.or(old));
                    stats.push(st);
                }
                (None, new) => {
                    inputs.push(new);
                    stats.push(SubStats::default());
                }
            }
        }
        self.inputs = inputs;
        self.stats = stats;
        self.plan = p.plan;
        self.view = p.view;
        if p.tist != self.tist_cfg {
            self.tist = p.tist.0.then(|| Tist::start(p.tist.1.unwrap_or(0)));
            self.tist_cfg = p.tist;
        }
        // only the seconds sent change: the time line goes on
        self.tai_utc = p.tai_utc;
        self.fic.clear();
    }

    /// Next frame: the FIC and every sub-channel in it (zeros where the input had nothing).
    pub fn next_frame(&mut self, unix_ms: u64) -> (Vec<u8>, Vec<StreamOut>) {
        if self.pending.as_ref().is_some_and(|p| self.frame >= p.at) {
            self.apply_pending();
        }
        let switches: Vec<fig::Switch> = {
            let mut a = self.announcements.lock();
            switches(&mut a, std::time::Instant::now())
        };
        // the services signalled: all but the hidden ones (their sub-channels stay as they are)
        {
            let hidden = self.hidden.lock();
            if *hidden != self.view_of {
                self.view_of = hidden.clone();
                self.view = view_of(&self.plan, &hidden);
                if let Some(p) = self.pending.as_mut() {
                    p.view = view_of(&p.plan, &hidden);
                }
            }
        }
        let reconf = self.pending.as_ref().map(|p| fic::Reconf { flags: p.flags, occurrence: (p.at % 250) as u8, next: &p.view });
        let fic = self.fic.frame(&self.view, self.frame, unix_ms, &switches, reconf.as_ref());
        // sub-channels that end have left the frames by now
        let left = self.pending.as_ref().filter(|p| self.frame + LEAVE >= p.at).map(|p| p.leaving.as_slice());
        let mut streams = Vec::with_capacity(self.plan.subs.len());
        for (i, s) in self.plan.subs.iter().enumerate() {
            if left.is_some_and(|l| l[i]) {
                continue;
            }
            let len = s.bytes();
            let st = &mut self.stats[i];
            st.frames += 1;
            let d = match self.inputs[i].as_mut() {
                Some(inp) => {
                    st.buffered = inp.buffered();
                    st.dropped = inp.dropped();
                    inp.frame(len)
                }
                None => None,
            };
            let data = match d {
                Some(d) if d.len() == len => d,
                _ => {
                    st.underruns += 1;
                    vec![0u8; len]
                }
            };
            streams.push(StreamOut { subch_id: s.subch_id, sad: s.start, tpl: s.tpl, data });
        }
        self.frame += 1;
        (fic, streams)
    }

    /// Next frame: FIC and the data of every sub-channel in the order of the plan.
    pub fn next(&mut self, unix_ms: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
        let (fic, streams) = self.next_frame(unix_ms);
        (fic, streams.into_iter().map(|s| s.data).collect())
    }

    fn step_tist(&mut self) -> Option<(u8, u32, u32)> {
        let tai_utc = self.tai_utc;
        let ts = self.tist.as_mut().map(|t| {
            let v = t.value(tai_utc);
            t.step();
            v
        });
        self.last_tist = ts;
        ts
    }

    /// Next frame as an EDI AF packet.
    pub fn next_edi(&mut self, unix_ms: u64) -> Vec<u8> {
        let frame = self.frame;
        let (fic, out) = self.next_frame(unix_ms);
        let ts = self.step_tist();
        let p = framing::edi_af(self.seq, frame, &fic, &streams(&out), ts);
        self.seq = self.seq.wrapping_add(1);
        p
    }

    /// The same frame as EDI and as ETI(NI).
    pub fn next_both(&mut self, unix_ms: u64) -> (Vec<u8>, Vec<u8>) {
        let frame = self.frame;
        let (fic, out) = self.next_frame(unix_ms);
        let ts = self.step_tist();
        let streams = streams(&out);
        let edi = framing::edi_af(self.seq, frame, &fic, &streams, ts);
        let eti = framing::eti(frame, &fic, &streams, ts.map(|v| v.2));
        self.seq = self.seq.wrapping_add(1);
        (edi, eti)
    }

    /// Next frame as ETI(NI).
    pub fn next_eti(&mut self, unix_ms: u64) -> Vec<u8> {
        let frame = self.frame;
        let (fic, out) = self.next_frame(unix_ms);
        let ts = self.step_tist().map(|v| v.2);
        framing::eti(frame, &fic, &streams(&out), ts)
    }
}

fn streams(out: &[StreamOut]) -> Vec<framing::Stream<'_>> {
    out.iter().map(|s| framing::Stream { subch_id: s.subch_id, sad: s.sad, tpl: s.tpl, data: &s.data }).collect()
}

#[cfg(test)]
mod tests;
