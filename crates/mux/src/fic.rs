//! FIC of one 24 ms frame: three FIBs (30 bytes of FIGs, end marker, CRC) filled from a carousel.
//! FIG 0/0 opens the first FIB of every fourth frame; the MCI (0/1, 0/2, 0/3, 0/8) comes about ten
//! times a second, labels and user applications once a second, linking and frequencies every 4 s
//! (as the national broadcasters send them: a radio that tunes in links the station to FM soon).
//! When it all does not fit (a full multiplex), every rate stretches, none stops.

use std::collections::VecDeque;
use std::time::Duration;

use crate::fig;
use crate::plan::Plan;

const FIB_DATA: usize = 30;
pub const FIC_LEN: usize = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mci,
    /// the configuration that follows, while a reconfiguration is announced
    NextMci,
    Labels,
    Apps,
    Info,
    Time,
    Links,
}

struct Job {
    kind: Kind,
    period: Duration,
    /// frame time of the next start
    next: Duration,
    queue: VecDeque<Vec<u8>>,
}

pub struct Fic {
    jobs: Vec<Job>,
    /// FIG 0/9 sent so far: which part of the experimental carousel comes next
    fig0_9_turn: u64,
}

/// A reconfiguration being announced (EN 300 401 clause 6.5).
pub struct Reconf<'a> {
    /// 1: the sub-channel organisation changes, 2: the service organisation, 3: both
    pub flags: u8,
    /// the lower part of the CIF count at which the next configuration applies
    pub occurrence: u8,
    pub next: &'a Plan,
}

fn crc16(data: &[u8]) -> u16 {
    dabforge_pad::crc::crc16(data)
}

impl Fic {
    pub fn new() -> Self {
        let job = |kind, ms| Job { kind, period: Duration::from_millis(ms), next: Duration::ZERO, queue: VecDeque::new() };
        Self {
            jobs: vec![job(Kind::Mci, 96), job(Kind::NextMci, 480), job(Kind::Labels, 1000), job(Kind::Apps, 1000), job(Kind::Info, 1000), job(Kind::Time, 1000), job(Kind::Links, 4_000)],
            fig0_9_turn: 0,
        }
    }

    /// Drops what is queued: the FIGs of a configuration that just ended must not go out.
    pub fn clear(&mut self) {
        for j in &mut self.jobs {
            j.queue.clear();
            j.next = Duration::ZERO;
        }
    }

    fn generate(kind: Kind, p: &Plan, next: Option<&Plan>, unix_ms: u64, turn: u64) -> Vec<Vec<u8>> {
        match kind {
            Kind::Mci => fig::mci(p, false),
            Kind::NextMci => next.map(|n| fig::mci(n, true)).unwrap_or_default(),
            Kind::Labels => fig::fig1_all(p),
            Kind::Apps => [fig::fig0_13(p), fig::fig0_14(p), fig::fig0_18(p)].concat(),
            Kind::Info => [vec![fig::fig0_9(p, turn)], fig::fig0_17(p), fig::fig0_5(p)].concat(),
            Kind::Time => vec![fig::fig0_10(unix_ms / 1000, (unix_ms % 1000) as u16)],
            Kind::Links => [fig::fig0_6(p), fig::fig0_21(p), fig::fig0_24(p)].concat(),
        }
    }

    /// The 96 FIC bytes of frame number `frame` (counted from 0, 24 ms each); `unix_ms` for FIG 0/10;
    /// `switches`: announcements on air (FIG 0/19 every 96 ms while there are any); `reconf`: the
    /// reconfiguration to announce in this frame.
    pub fn frame(&mut self, p: &Plan, frame: u64, unix_ms: u64, switches: &[fig::Switch], reconf: Option<&Reconf>) -> Vec<u8> {
        let now = Duration::from_millis(frame * 24);
        let mut fibs: [Vec<u8>; 3] = Default::default();
        if frame % 4 == 0 {
            fibs[0].extend(fig::fig0_0(p, (frame % 5000) as u16, reconf.map(|r| (r.flags, r.occurrence))));
        }
        if frame % 4 == 2 && !switches.is_empty() {
            for f in fig::fig0_19(switches) {
                if let Some(fib) = fibs.iter_mut().find(|b| b.len() + f.len() <= FIB_DATA) {
                    fib.extend(f);
                }
            }
        }
        // start the jobs that are due
        let mut turn = self.fig0_9_turn;
        for j in &mut self.jobs {
            if j.queue.is_empty() && now >= j.next {
                // a FIG that fits no FIB would block the job for ever
                j.queue = Self::generate(j.kind, p, reconf.map(|r| r.next), unix_ms, turn).into_iter().filter(|f| f.len() <= FIB_DATA).collect();
                j.next = now + j.period;
                if j.kind == Kind::Info {
                    turn += 1;
                }
            }
        }
        self.fig0_9_turn = turn;
        // The most overdue first, against each job's own period (ties: the MCI, then the others in
        // order). The MCI of a full multiplex takes most of the FIC, and as the most urgent job it
        // started again as soon as it was out: a 21-station multiplex sent nothing but FIG 0/0 to 0/8,
        // no labels, no ECC, no programme types. Now a job that waits gains on the others and all the
        // repetition rates stretch together. A FIG that does not fit waits for the next frame, and
        // smaller ones of the other jobs may still fill what is left.
        let late = |j: &Job| (now + j.period).saturating_sub(j.next).as_secs_f64() / j.period.as_secs_f64();
        let mut order: Vec<usize> = (0..self.jobs.len()).filter(|&i| !self.jobs[i].queue.is_empty()).collect();
        order.sort_by(|&a, &b| late(&self.jobs[b]).total_cmp(&late(&self.jobs[a])).then(a.cmp(&b)));
        for i in order {
            let j = &mut self.jobs[i];
            while let Some(f) = j.queue.front() {
                let Some(fib) = fibs.iter_mut().find(|b| b.len() + f.len() <= FIB_DATA) else { break };
                fib.extend_from_slice(f);
                j.queue.pop_front();
            }
        }
        let mut out = Vec::with_capacity(FIC_LEN);
        for b in fibs {
            let mut fib = b;
            if fib.len() < FIB_DATA {
                fib.push(0xFF); // end marker, then padding
                fib.resize(FIB_DATA, 0x00);
            }
            let c = crc16(&fib);
            fib.extend_from_slice(&c.to_be_bytes());
            out.extend(fib);
        }
        out
    }
}

impl Default for Fic {
    fn default() -> Self {
        Self::new()
    }
}
