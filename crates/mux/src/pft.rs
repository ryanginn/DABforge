//! EDI over links that lose packets (TS 102 821 clause 7): an AF packet is cut into PF fragments
//! that each fit a datagram, optionally protected with Reed-Solomon RS(255,207) and spread over the
//! fragments so that the loss of some of them can be made good. The layout is the one ODR-DabMux
//! writes and reads.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use dabforge_pad::crc::crc16;

use crate::rs;

/// Parity bytes of a chunk.
const P: usize = 48;
/// Data bytes of a chunk at most.
const K_MAX: usize = 207;
/// The longest AF packet that is put together: far more than a frame of a multiplex takes.
const AF_MAX: usize = 65_536;
/// What the fragments of such a packet hold at most, with the parity of every chunk.
const BLOCK_MAX: usize = AF_MAX.div_ceil(K_MAX) * (K_MAX + P);

/// One PF fragment as it came.
#[derive(Debug, Clone, PartialEq)]
pub struct Fragment {
    pub pseq: u16,
    pub findex: u32,
    pub fcount: u32,
    /// with Reed-Solomon: data bytes of a chunk, and zero bytes added to the last chunk
    pub fec: Option<(u8, u8)>,
    pub payload: Vec<u8>,
}

/// Reads a PF fragment (a whole datagram). None: not one, or its header is damaged.
pub fn read(d: &[u8]) -> Option<Fragment> {
    if d.len() < 14 || &d[..2] != b"PF" {
        return None;
    }
    let pseq = u16::from_be_bytes([d[2], d[3]]);
    let findex = u32::from_be_bytes([0, d[4], d[5], d[6]]);
    let fcount = u32::from_be_bytes([0, d[7], d[8], d[9]]);
    let flags = u16::from_be_bytes([d[10], d[11]]);
    let (has_fec, has_addr, plen) = (flags & 0x8000 != 0, flags & 0x4000 != 0, usize::from(flags & 0x3FFF));
    let mut at = 12;
    let fec = if has_fec {
        let v = (*d.get(at)?, *d.get(at + 1)?);
        at += 2;
        Some(v)
    } else {
        None
    };
    if has_addr {
        at += 4;
    }
    let crc = d.get(at..at + 2)?;
    if crc16(&d[..at]).to_be_bytes() != crc {
        return None;
    }
    at += 2;
    let payload = d.get(at..at + plen)?.to_vec();
    if fcount == 0 || findex >= fcount || fec.is_some_and(|(k, _)| k == 0 || usize::from(k) > K_MAX) {
        return None;
    }
    // so many fragments of this length belong to no AF packet: what the header says decides how
    // much memory the packet takes while it is put together
    if plen == 0 || fcount as usize > BLOCK_MAX / plen {
        return None;
    }
    Some(Fragment { pseq, findex, fcount, fec, payload })
}

/// The fragments of an AF packet, each ready to go out as a datagram. `fec`: how many fragments may
/// get lost and the packet still arrive (0: no protection, the packet is only cut up).
pub fn write(pseq: u16, af: &[u8], fec: u8) -> Vec<Vec<u8>> {
    let (payloads, rs_info): (Vec<Vec<u8>>, Option<(u8, u8)>) = if fec == 0 {
        (af.chunks(1400).map(<[u8]>::to_vec).collect(), None)
    } else {
        // chunks of the same length, each followed by its parity
        let chunks = af.len().div_ceil(K_MAX).max(1);
        let k = af.len().div_ceil(chunks);
        let zeros = chunks * k - af.len();
        let mut padded = af.to_vec();
        padded.resize(chunks * k, 0);
        let mut block = Vec::with_capacity(chunks * (k + P));
        for c in padded.chunks(k) {
            // the code is over 207 bytes: a shorter chunk counts as followed by zeros
            let mut full = [0u8; K_MAX];
            full[..k].copy_from_slice(c);
            block.extend_from_slice(c);
            block.extend(rs::parity_from(&full, P, 1));
        }
        // so many fragments that losing `fec` of them takes no more than the parity of a chunk
        let max_payload = (chunks * P) / (usize::from(fec) + 1);
        let count = block.len().div_ceil(max_payload.max(1));
        let size = block.len().div_ceil(count);
        // byte i of the block goes to fragment i mod count: a lost fragment is spread thin
        let payloads = (0..count).map(|i| (0..size).map(|j| block.get(j * count + i).copied().unwrap_or(0)).collect()).collect();
        (payloads, Some((k as u8, zeros as u8)))
    };
    let fcount = payloads.len() as u32;
    payloads
        .into_iter()
        .enumerate()
        .map(|(i, payload)| {
            let mut d = Vec::with_capacity(payload.len() + 16);
            d.extend_from_slice(b"PF");
            d.extend_from_slice(&pseq.to_be_bytes());
            d.extend_from_slice(&(i as u32).to_be_bytes()[1..]);
            d.extend_from_slice(&fcount.to_be_bytes()[1..]);
            let plen = payload.len() as u16 | if rs_info.is_some() { 0x8000 } else { 0 };
            d.extend_from_slice(&plen.to_be_bytes());
            if let Some((k, z)) = rs_info {
                d.push(k);
                d.push(z);
            }
            let c = crc16(&d);
            d.extend_from_slice(&c.to_be_bytes());
            d.extend(payload);
            d
        })
        .collect()
}

#[derive(Default)]
struct Building {
    fcount: u32,
    fec: Option<(u8, u8)>,
    /// payload length of the fragments (all the same with Reed-Solomon)
    plen: usize,
    parts: BTreeMap<u32, Vec<u8>>,
}

impl Building {
    /// The AF packet when all of it is there, or when Reed-Solomon can make up for what is not.
    /// The second value: whether Reed-Solomon had to.
    fn packet(&self, last_try: bool) -> Option<(Vec<u8>, bool)> {
        let have = self.parts.len() as u32;
        let Some((k, zeros)) = self.fec else {
            return (have == self.fcount).then(|| (self.parts.values().flatten().copied().collect(), false));
        };
        if have < self.fcount && !last_try {
            return None;
        }
        let (k, count, plen) = (usize::from(k), self.fcount as usize, self.plen);
        let chunks = (count * plen) / (k + P);
        if chunks == 0 {
            return None;
        }
        // back in the order it was in before it was spread over the fragments
        let mut block = vec![0u8; count * plen];
        let mut missing = vec![false; count];
        for (j, gone) in missing.iter_mut().enumerate() {
            match self.parts.get(&(j as u32)) {
                Some(p) => {
                    for (n, &b) in p.iter().take(plen).enumerate() {
                        block[n * count + j] = b;
                    }
                }
                None => *gone = true,
            }
        }
        let mut out = Vec::with_capacity(chunks * k);
        for c in 0..chunks {
            let at = c * (k + P);
            // the codeword: the data, zeros up to 207, the parity
            let mut word = [0u8; 255];
            word[..k].copy_from_slice(&block[at..at + k]);
            word[K_MAX..].copy_from_slice(&block[at + k..at + k + P]);
            let erased: Vec<usize> = (0..k + P).filter(|o| missing[(at + o) % count]).map(|o| if o < k { o } else { K_MAX + o - k }).collect();
            if !rs::repair(&mut word, &erased, P, 1) {
                return None;
            }
            out.extend_from_slice(&word[..k]);
        }
        out.truncate(out.len().saturating_sub(usize::from(zeros)));
        Some((out, have < self.fcount))
    }
}

/// Whose datagrams are taken. EDI in datagrams carries no proof of its sender: whoever reaches the
/// port can send fragments, and their packet numbers cannot tell them from the real ones.
#[derive(Debug, Clone, PartialEq)]
pub enum Senders {
    /// anyone
    Any,
    /// this address only
    Only(IpAddr),
    /// the first one heard; another takes its place once it has been silent for `SILENT`
    First,
}

/// How long the sender that is taken has to be silent before another one is.
pub const SILENT: Duration = Duration::from_secs(5);

impl Senders {
    /// "" or "any", "first", or an address.
    pub fn parse(text: &str) -> Result<Senders, String> {
        match text.trim() {
            "" | "any" => Ok(Senders::Any),
            "first" => Ok(Senders::First),
            address => address.parse().map(|a: IpAddr| Senders::Only(a.to_canonical())).map_err(|_| format!("'{address}' is neither an address nor \"first\"")),
        }
    }
}

/// Lets through the datagrams of the sender that is taken, in front of an `Assembler`.
pub struct Gate {
    rule: Senders,
    /// with `First`: the sender that is taken, and when it was last heard
    kept: Option<(IpAddr, Instant)>,
    /// datagrams of other senders
    pub refused: u64,
}

impl Gate {
    pub fn new(rule: Senders) -> Self {
        Self { rule, kept: None, refused: 0 }
    }

    /// Whether a datagram that came from `from` at `now` is taken.
    pub fn takes(&mut self, from: IpAddr, now: Instant) -> bool {
        let from = from.to_canonical();
        let taken = match &self.rule {
            Senders::Any => true,
            Senders::Only(a) => *a == from,
            Senders::First => match self.kept {
                Some((a, _)) if a == from => true,
                Some((_, heard)) => now.saturating_duration_since(heard) >= SILENT,
                None => true,
            },
        };
        if !taken {
            self.refused += 1;
        } else if self.rule == Senders::First {
            self.kept = Some((from, now));
        }
        taken
    }

    /// The sender that is taken, when the rule names one or one was heard.
    pub fn sender(&self) -> Option<IpAddr> {
        match &self.rule {
            Senders::Any => None,
            Senders::Only(a) => Some(*a),
            Senders::First => self.kept.map(|(a, _)| a),
        }
    }
}

/// What the assembler has seen so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counts {
    /// fragments read
    pub fragments: u64,
    /// AF packets given out
    pub packets: u64,
    /// of those, how many needed Reed-Solomon to make up for lost fragments
    pub repaired: u64,
    /// AF packets given up: too much of them was lost
    pub lost: u64,
}

/// Puts AF packets back together from PF fragments in the order they arrive. A packet is given out
/// as soon as all its fragments are there; one with fragments missing is tried with Reed-Solomon
/// once fragments of two packets after it have come.
///
/// The packet numbers are followed from one fragment to the next. A fragment numbered somewhere
/// else (the sender started again and counts from 0, the link was down for a while, or a datagram
/// of someone else) is not believed at once: it waits, and only when the fragments after it are
/// numbered there too does the assembler go on from there, with the ones that waited. One stray
/// datagram changes nothing.
#[derive(Default)]
pub struct Assembler {
    open: BTreeMap<u16, Building>,
    /// the newest packet number seen
    newest: Option<u16>,
    /// fragments in a row that were numbered somewhere else, and the newest number among them
    elsewhere: Option<(u16, Vec<Fragment>)>,
    pub counts: Counts,
}

/// A fragment this many packets before or after the newest follows on from it: a straggler, or
/// the next one after packets that were lost on the way.
const NEAR: i32 = 8;
/// So many fragments in a row numbered somewhere else: the numbering has moved there.
const MOVED: usize = 6;

/// How far `a` is ahead of `b`, numbers going round at 65536.
fn ahead(a: u16, b: u16) -> i32 {
    i32::from(a.wrapping_sub(b) as i16)
}

fn near(a: u16, b: u16) -> bool {
    (-NEAR..=NEAR).contains(&ahead(a, b))
}

impl Assembler {
    /// One datagram. AF packets that are whole now go to `on_packet`. A datagram that is no PF
    /// fragment but an AF packet (EDI without PFT) goes through as it is.
    pub fn push(&mut self, datagram: &[u8], mut on_packet: impl FnMut(Vec<u8>)) {
        if datagram.starts_with(b"AF") {
            self.counts.packets += 1;
            return on_packet(datagram.to_vec());
        }
        let Some(f) = read(datagram) else { return };
        self.counts.fragments += 1;
        match self.newest {
            Some(n) if !near(f.pseq, n) => {
                // numbered somewhere else: believed when the ones after it agree
                let (at, mut held) = match self.elsewhere.take() {
                    Some((at, held)) if near(f.pseq, at) => (if ahead(f.pseq, at) > 0 { f.pseq } else { at }, held),
                    _ => (f.pseq, Vec::new()),
                };
                held.push(f);
                if held.len() < MOVED {
                    self.elsewhere = Some((at, held));
                    return;
                }
                // the numbering has moved: what was open belongs to the old one
                self.counts.lost += self.open.len() as u64;
                self.open.clear();
                self.newest = Some(at);
                for f in held {
                    self.take(f, &mut on_packet);
                }
            }
            _ => {
                self.elsewhere = None;
                if self.newest.is_none_or(|n| ahead(f.pseq, n) > 0) {
                    self.newest = Some(f.pseq);
                }
                self.take(f, &mut on_packet);
            }
        }
    }

    /// A fragment whose number follows on from the newest.
    fn take(&mut self, f: Fragment, on_packet: &mut impl FnMut(Vec<u8>)) {
        let newest = self.newest.unwrap_or(f.pseq);
        // a straggler of a packet that was given out or given up
        if ahead(newest, f.pseq) > NEAR {
            return;
        }
        let pseq = f.pseq;
        let b = self.open.entry(pseq).or_insert_with(|| Building { fcount: f.fcount, fec: f.fec, plen: 0, parts: BTreeMap::new() });
        if b.fcount != f.fcount || b.fec != f.fec {
            return;
        }
        // the last fragment of an unprotected packet is shorter: the length of the others counts
        if f.findex + 1 < f.fcount || b.plen == 0 {
            b.plen = b.plen.max(f.payload.len());
        }
        b.parts.insert(f.findex, f.payload);
        // whole: out at once
        if let Some((af, repaired)) = self.open.get(&pseq).and_then(|b| b.packet(false)) {
            self.open.remove(&pseq);
            self.counts.packets += 1;
            self.counts.repaired += u64::from(repaired);
            on_packet(af);
        }
        // older ones that will get no more fragments: with Reed-Solomon, or not at all
        let old: Vec<u16> = self.open.keys().copied().filter(|p| ahead(newest, *p) >= 2).collect();
        for p in old {
            if let Some(b) = self.open.remove(&p) {
                match b.packet(true) {
                    Some((af, repaired)) => {
                        self.counts.packets += 1;
                        self.counts.repaired += u64::from(repaired);
                        on_packet(af);
                    }
                    None => self.counts.lost += 1,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn af(len: usize, seed: u8) -> Vec<u8> {
        let mut v = b"AF".to_vec();
        v.extend((0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)));
        v
    }

    #[test]
    fn a_packet_cut_up_comes_back() {
        for fec in [0u8, 1, 2, 3] {
            let packet = af(1937, fec);
            let frags = write(7, &packet, fec);
            assert!(frags.len() > 1);
            assert!(frags.iter().all(|f| f.len() < 1472), "every fragment fits a datagram");
            let mut a = Assembler::default();
            let mut got = Vec::new();
            for f in &frags {
                a.push(f, |p| got.push(p));
            }
            assert_eq!(got.as_slice(), std::slice::from_ref(&packet), "fec {fec}");
            assert_eq!(a.counts.repaired, 0);
        }
    }

    #[test]
    fn lost_fragments_are_made_good_up_to_the_protection() {
        let packets: Vec<Vec<u8>> = (0..6u8).map(|n| af(2400 + usize::from(n) * 7, n)).collect();
        let mut a = Assembler::default();
        let mut got = Vec::new();
        for (n, p) in packets.iter().enumerate() {
            let frags = write(65_533u16.wrapping_add(n as u16), p, 2);
            for (i, f) in frags.iter().enumerate() {
                // packet 1 loses two fragments (within the protection), packet 3 loses four
                let drop = (n == 1 && (i == 0 || i == 3)) || (n == 3 && i < 4);
                if !drop {
                    a.push(f, |p| got.push(p));
                }
            }
        }
        // the ones after a hole come out before it is closed: by content, not by order
        assert!(got.contains(&packets[1]), "two lost fragments are made good");
        assert!(!got.contains(&packets[3]), "four are too many");
        for n in [0, 2, 4] {
            assert!(got.contains(&packets[n]), "packet {n}");
        }
        assert_eq!((a.counts.repaired, a.counts.lost), (1, 1));
    }

    #[test]
    fn a_damaged_header_is_no_fragment() {
        let mut f = write(1, &af(300, 9), 1).remove(0);
        assert!(read(&f).is_some());
        f[5] ^= 0x40;
        assert!(read(&f).is_none());
    }

    /// Every packet of `numbers` cut up and pushed; how many came out, and the first number that did.
    fn sent(a: &mut Assembler, numbers: impl Iterator<Item = u16>) -> (usize, Option<u16>) {
        let (mut got, mut first) = (0usize, None);
        for n in numbers {
            let before = got;
            for f in write(n, &af(1937, n as u8), 2) {
                a.push(&f, |_| got += 1);
            }
            if got > before && first.is_none() {
                first = Some(n);
            }
        }
        (got, first)
    }

    /// A datagram as anyone could send it: a header that is right in itself, with Reed-Solomon.
    fn forged(pseq: u16, findex: u32, fcount: u32, plen: usize) -> Vec<u8> {
        let mut d = b"PF".to_vec();
        d.extend_from_slice(&pseq.to_be_bytes());
        d.extend_from_slice(&findex.to_be_bytes()[1..]);
        d.extend_from_slice(&fcount.to_be_bytes()[1..]);
        d.extend_from_slice(&((plen as u16) | 0x8000).to_be_bytes());
        d.extend_from_slice(&[207, 0]);
        let c = crc16(&d);
        d.extend_from_slice(&c.to_be_bytes());
        d.resize(d.len() + plen, 0);
        d
    }

    #[test]
    fn a_sender_that_starts_again_is_followed_at_once() {
        // wherever its old numbering stood, also right at the point where the numbers go round
        for ran in [3u16, 9, 10, 100, 5_000, 20_000, 32_000, 32_768, 40_000, 65_535] {
            let mut a = Assembler::default();
            // the last packets of its first run: the assembler stands where that run ended
            let last = ran.saturating_sub(20)..ran;
            assert_eq!(sent(&mut a, last.clone()).0, last.len(), "before the restart every packet arrives");
            let (after, first) = sent(&mut a, 0..200);
            assert!(first.is_some_and(|n| n <= 8), "after {ran} packets: the first one out is {first:?}");
            assert!(after >= 192, "after {ran} packets: {after} of the next 200");
        }
    }

    #[test]
    fn a_long_gap_is_followed_at_once() {
        let mut a = Assembler::default();
        assert_eq!(sent(&mut a, 0..50).0, 50);
        // the link was down for a minute
        let (after, first) = sent(&mut a, 2_550..2_750);
        assert_eq!((after, first), (200, Some(2_550)), "none of them is lost over it");
    }

    #[test]
    fn one_datagram_numbered_far_away_changes_nothing() {
        for stray in [30_000u16, 49_000, 60, 9] {
            let mut a = Assembler::default();
            assert_eq!(sent(&mut a, 0..50).0, 50);
            a.push(&forged(stray.wrapping_add(50), 0, 2, 100), |_| panic!("no packet from it"));
            let (after, _) = sent(&mut a, 50..1_050);
            assert_eq!(after, 1_000, "a stray datagram numbered {stray} ahead");
        }
        // one numbered just ahead is taken for the next packet: a few are lost, then it goes on
        let mut a = Assembler::default();
        assert_eq!(sent(&mut a, 0..50).0, 50);
        a.push(&forged(57, 0, 2, 100), |_| panic!("no packet from it"));
        assert!(sent(&mut a, 50..1_050).0 >= 992);
        // some of them between the real ones: the real ones still agree with each other
        let mut a = Assembler::default();
        let mut got = 0usize;
        for n in 0..500u16 {
            for (i, f) in write(n, &af(1937, n as u8), 2).iter().enumerate() {
                a.push(f, |_| got += 1);
                if i % 2 == 0 {
                    a.push(&forged(40_000u16.wrapping_add(n), 0, 2, 100), |_| {});
                }
            }
        }
        assert_eq!(got, 500);
    }

    /// The real sender, then six datagrams of someone else numbered far away, then one more of
    /// those before every fourth real fragment. How many real packets come out.
    fn with_someone_else_between(rule: Senders) -> (usize, u64) {
        let (mux, other): (IpAddr, IpAddr) = ("192.0.2.1".parse().unwrap(), "198.51.100.7".parse().unwrap());
        let (mut gate, mut a, now) = (Gate::new(rule), Assembler::default(), Instant::now());
        let mut got = 0usize;
        let mut push = |from: IpAddr, d: &[u8], got: &mut usize| {
            if gate.takes(from, now) {
                a.push(d, |_| *got += 1);
            }
        };
        for n in 0..50u16 {
            for f in write(n, &af(1937, n as u8), 2) {
                push(mux, &f, &mut got);
            }
        }
        for i in 0..6u16 {
            push(other, &forged(40_000 + i, 0, 2, 100), &mut got);
        }
        let mut real = 0u32;
        for n in 50..1_050u16 {
            for f in write(n, &af(1937, n as u8), 2) {
                if real % 4 == 0 {
                    push(other, &forged(40_006u16.wrapping_add((real / 64) as u16), 0, 2, 100), &mut got);
                }
                real += 1;
                push(mux, &f, &mut got);
            }
        }
        (got, gate.refused)
    }

    #[test]
    fn only_the_sender_that_is_taken_gets_through() {
        for rule in [Senders::Only("192.0.2.1".parse().unwrap()), Senders::First] {
            let (got, refused) = with_someone_else_between(rule.clone());
            assert_eq!(got, 1_050, "{rule:?}: every real packet");
            assert!(refused > 4_000, "{rule:?}: {refused} refused");
        }
        // taken from anyone, the same datagrams hold the real sender off: what the rule is for
        assert!(with_someone_else_between(Senders::Any).0 < 1_050);
    }

    #[test]
    fn the_first_sender_is_kept_until_it_is_silent() {
        let (one, two): (IpAddr, IpAddr) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut gate = Gate::new(Senders::First);
        assert!(gate.takes(one, at(0)));
        assert!(!gate.takes(two, at(1)));
        assert!(gate.takes(one, at(4)));
        assert!(!gate.takes(two, at(8)), "silent for four seconds only");
        assert!(gate.takes(two, at(9)), "the first one has gone: the other is taken");
        assert!(!gate.takes(one, at(10)));
        assert_eq!((gate.sender(), gate.refused), (Some(two), 3));
        // an address written the IPv6 way for an IPv4 sender is the same sender
        let mut gate = Gate::new(Senders::parse("192.0.2.1").unwrap());
        assert!(gate.takes("::ffff:192.0.2.1".parse().unwrap(), at(0)));
        assert!(!gate.takes(two, at(0)));
        assert_eq!(Senders::parse("first"), Ok(Senders::First));
        assert_eq!(Senders::parse(""), Ok(Senders::Any));
        assert!(Senders::parse("mux.example").is_err());
    }

    #[test]
    fn a_header_cannot_ask_for_more_than_a_packet_takes() {
        // 16 million fragments of 1400 bytes
        assert!(read(&forged(100, 0, 0xFF_FFFF, 1400)).is_none());
        assert!(read(&forged(100, 0, 60, 1400)).is_none(), "more than the longest packet with its parity");
        assert!(read(&forged(100, 0, 57, 1400)).is_some());
        assert!(read(&forged(100, 0, 2, 0)).is_none(), "fragments that carry nothing");
        let mut a = Assembler::default();
        assert_eq!(sent(&mut a, 90..100).0, 10);
        a.push(&forged(100, 0, 0xFF_FFFF, 1400), |_| panic!("no packet from it"));
        // as many fragments as pass, of a packet that never gets whole: given up two packets on
        a.push(&forged(100, 0, 80_000, 1), |_| panic!("no packet from it"));
        a.push(&forged(100, 1, 80_000, 1), |_| panic!("no packet from it"));
        a.push(&forged(100, 2, 80_000, 1_000), |_| panic!("no packet from it"));
        assert_eq!(sent(&mut a, 101..301).0, 200, "the stream goes on");
        assert!(a.open.len() <= 2);
    }

    #[test]
    fn edi_without_pft_goes_through() {
        let mut a = Assembler::default();
        let mut got = Vec::new();
        a.push(&af(100, 3), |p| got.push(p));
        assert_eq!(got, [af(100, 3)]);
    }
}
