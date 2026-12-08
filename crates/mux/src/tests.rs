//! The mux checked with the MagicDAB receiver: frames go in as ETI, the decoded ensemble must match
//! the config. EDI framing checked with MagicDAB's AF parser.

use std::time::{Duration, Instant};

use dabforge_config::Config;
use magicdab_dab::ensemble::Ensemble;
use magicdab_dab::receiver::{EtiFrame, ReceiverHandle, RxEvent};

use super::*;

const CFG: &str = r#"
[[mux]]
id = "t"
eid = "0x3001"
ecc = "0xE2"
label = "Test Mux"
short_label = "Test"
local_time_offset = "+1"

[[mux.service]]
id = "one"
sid = "0x3101"
label = "Łódź Radio"
short_label = "Łódź"
pty = 10
[[mux.service.component]]
subchannel = "one"
user_apps = ["slideshow"]

[[mux.service]]
id = "two"
sid = "0x3102"
label = "Station Two"
short_label = "Two"
[[mux.service.component]]
subchannel = "two"

[[mux.service]]
id = "spi"
sid = "0xE2300001"
label = "Programme Guide"
short_label = "Guide"
[[mux.service.component]]
subchannel = "spi"
user_apps = ["spi"]
data_type = 60
packet_address = 1
data_groups = true

[[mux.subchannel]]
id = "one"
subch_id = 1
kind = "dabplus"
bitrate = 104
protection = "3-A"
input = { kind = "zmq", uri = "tcp://*:9001" }

[[mux.subchannel]]
id = "two"
subch_id = 2
kind = "dabplus"
bitrate = 192
protection = "2-A"
input = { kind = "zmq", uri = "tcp://*:9002" }

[[mux.subchannel]]
id = "spi"
subch_id = 6
kind = "enhanced_packet"
bitrate = 64
protection = "3-A"
input = { kind = "file", path = "/dev/null" }

[[mux.linkage_set]]
lsn = "0x2B1"
hard = true
active = true
key_service = "one"
[[mux.linkage_set.link]]
kind = "fm"
id = "0x3101"

[[mux.frequency_info]]
id = "fm"
modulation = "fm"
ident = "0x3101"
continuity = true
frequencies = ["103.2", "99.0"]

[[mux.other_service]]
sid = "0x3101"
ensembles = ["0x3002"]
"#;

fn decode(m: &mut Multiplexer, frames: usize) -> Ensemble {
    let rx = ReceiverHandle::start();
    rx.set_eti_mode(true);
    // the receiver looks at the mode when its queue starts anew: one that started before the
    // line above waits for samples and takes no frame
    rx.queue.reset();
    std::thread::sleep(Duration::from_millis(300));
    let mut last = None;
    let ms = 1_764_400_000_000u64;
    for i in 0..frames {
        let (fic, data) = m.next(ms + i as u64 * 24);
        let streams = m.plan.subs.iter().zip(data).map(|(s, d)| (s.subch_id, d)).collect();
        rx.eti.send_timeout(EtiFrame { fic, streams }, Duration::from_secs(10)).expect("the receiver takes no frames");
        // the receiver sends its ensemble at most now and then: feed at a steady pace
        std::thread::sleep(Duration::from_millis(5));
        while let Ok(ev) = rx.events.try_recv() {
            if let RxEvent::Ensemble(e, _) = ev {
                last = Some(e);
            }
        }
    }
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        if let Ok(RxEvent::Ensemble(e, _)) = rx.events.recv_timeout(Duration::from_millis(200)) {
            last = Some(e);
        }
    }
    (*last.expect("no ensemble decoded")).clone()
}

#[test]
fn ensemble_decodes_as_configured() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    // 10 s of frames: labels go out once a second, links every 4 s
    let e = decode(&mut m, 450);
    eprintln!(
        "decoded: eid {:?} ecc {:?} lto {:?} label {:?} services {:?} subch {:?} linkage {} fi {} oe {} time {:?}",
        e.eid,
        e.ecc,
        e.lto,
        e.label,
        e.services.keys().collect::<Vec<_>>(),
        e.subchannels.keys().collect::<Vec<_>>(),
        e.linkage.len(),
        e.frequency_info.len(),
        e.oe_services.len(),
        e.time
    );
    assert_eq!(e.eid, Some(0x3001));
    assert_eq!(e.ecc, Some(0xE2));
    assert_eq!(e.lto, Some(2));
    let l = e.label.as_ref().unwrap();
    assert_eq!((l.text.trim(), l.short.trim()), ("Test Mux", "Test"));

    let one = &e.services[&0x3101];
    let l = one.label.as_ref().unwrap();
    assert_eq!((l.text.trim(), l.short.trim()), ("Łódź Radio", "Łódź"));
    assert_eq!(one.pty, Some(10));
    let c = &one.components[0];
    assert!(c.is_dabplus());
    assert_eq!(c.subch_id, Some(1));
    assert_eq!(c.user_apps[0].ua_type, 2);
    assert_eq!(c.user_apps[0].xpad_app_type, Some(12));

    let spi = &e.services[&0xE2300001];
    assert!(spi.is_data);
    assert_eq!(spi.components[0].packet_address, Some(1));
    assert_eq!(spi.components[0].user_apps[0].ua_type, 7);

    let s1 = &e.subchannels[&1];
    assert_eq!((s1.start, s1.size, s1.bitrate), (0, 78, 104));
    let s2 = &e.subchannels[&2];
    assert_eq!((s2.start, s2.size, s2.bitrate), (78, 192, 192));
    assert_eq!(e.subchannels[&6].fec_scheme, 1);

    let ls = e.linkage.iter().find(|l| l.lsn == 0x2B1).expect("linkage set");
    assert!(ls.hard && ls.active);
    assert_eq!(ls.key_sid, Some(0x3101));
    assert!(ls.ids.iter().any(|i| i.kind == 1 && i.id == 0x3101), "{:?}", ls.ids);

    let fi = e.frequency_info.iter().find(|f| f.rm == 8).expect("FM frequencies");
    let mut khz: Vec<u32> = fi.frequencies.iter().map(|f| f.khz).collect();
    khz.sort();
    assert_eq!(khz, [99_000, 103_200]);
    assert!(e.oe_services.iter().any(|o| o.sid == 0x3101 && o.eids == [0x3002]));
    assert!(e.time.is_some());
}

#[test]
fn edi_parses() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    for _ in 0..10 {
        let p = m.next_edi(0);
        let f = magicdab_dab::eti::parse_af(&p).expect("AF packet");
        assert_eq!(f.fic.len(), 96);
        assert_eq!(f.streams.iter().map(|(id, d)| (*id, d.len())).collect::<Vec<_>>(), [(1, 312), (2, 576), (6, 192)]);
    }
    let e = m.next_eti(0);
    assert_eq!(e.len(), framing::ETI_FRAME);
    assert!(magicdab_dab::eti::parse_eti(&e).is_some());
}

#[test]
fn fic_carries_every_fig() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let mut seen = std::collections::BTreeMap::new();
    for i in 0..450u64 {
        let (fic, _) = m.next(1_764_400_000_000 + i * 24);
        for fib in fic.chunks(32) {
            assert_eq!(dabforge_pad::crc::crc16(&fib[..30]), u16::from_be_bytes([fib[30], fib[31]]), "FIB CRC");
            let mut p = 0;
            while p < 30 && fib[p] != 0xFF {
                let t = fib[p] >> 5;
                let len = (fib[p] & 0x1F) as usize;
                let key = if t == 0 { format!("0/{}", fib[p + 1] & 0x1F) } else { format!("{t}/{}", fib[p + 1] & 0x07) };
                *seen.entry(key).or_insert(0) += 1;
                p += 1 + len;
            }
        }
    }
    eprintln!("{seen:?}");
    for k in ["0/0", "0/1", "0/2", "0/3", "0/8", "0/9", "0/10", "0/13", "0/14", "0/17", "0/6", "0/21", "0/24", "1/0", "1/1", "1/5"] {
        assert!(seen.contains_key(k), "FIG {k} missing: {seen:?}");
    }
}

#[test]
fn eti_frame_length_as_odr() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let e = m.next_eti(0);
    let nst = usize::from(e[5] & 0x7F);
    let fl = (usize::from(e[6] & 0x07) << 8) | usize::from(e[7]);
    // FL: STC, EOH and MST; then EOF (CRC of MST, RFU) and TIST
    let mst = 8 + 4 * nst + 4;
    let eof = 8 + 4 * fl;
    let mst_words = (eof - mst) / 4;
    assert_eq!(fl, nst + 1 + mst_words);
    assert_eq!(dabforge_pad::crc::crc16(&e[mst..eof]), u16::from_be_bytes([e[eof], e[eof + 1]]), "EOF CRC right after MST");
    assert_eq!(&e[eof + 2..eof + 8], &[0xFF; 6], "RFU and no TIST");
    assert_eq!(framing::eti_len(&e), eof + 8);
    assert!(e[eof + 8..].iter().all(|&b| b == 0x55));
}

#[test]
fn zmq_messages_as_odr() {
    use crate::output::{ZmqGroup, ZMQ_FRAMES};
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let mut g = ZmqGroup::new(true);
    let mut msgs = Vec::new();
    // from frame 1: the frames before the next transmission frame are not sent
    m.next_eti(0);
    for _ in 1..13 {
        let f = m.frame;
        let e = m.next_eti(0);
        msgs.extend(g.push(f, &e, Some((5, 1000, 0))));
    }
    assert_eq!(msgs.len(), 2);
    let msg = &msgs[0];
    assert_eq!(u32::from_le_bytes(msg[..4].try_into().unwrap()), 1);
    let lens: Vec<usize> = (0..ZMQ_FRAMES).map(|i| i16::from_le_bytes([msg[4 + 2 * i], msg[5 + 2 * i]]) as usize).collect();
    let mut pos = 4 + 2 * ZMQ_FRAMES;
    for (i, &n) in lens.iter().enumerate() {
        let f = &msg[pos..pos + n];
        assert_eq!(n, framing::eti_len(f), "frame without padding");
        assert_eq!(f[4] as usize, 4 + i, "FCT: starts at frame 4");
        assert!(magicdab_dab::eti::parse_eti(f).is_some());
        pos += n;
    }
    // per frame: UTCO, EDI time, DLFC, separator
    let meta = &msg[pos..];
    assert_eq!(meta.len(), ZMQ_FRAMES * (5 + 7 + 5 + 3));
    assert_eq!(&meta[..5], &[1, 0, 2, 0, 5]);
    assert_eq!(&meta[5..12], &[2, 0, 4, 0, 0, 0x03, 0xE8]);
    assert_eq!(&meta[12..17], &[3, 0, 2, 0, 4]);
    assert_eq!(&meta[17..20], &[0, 0, 0]);
    // a frame skipped (output held) drops the message begun
    let mut g = ZmqGroup::default();
    let e = m.next_eti(0);
    assert!(g.push(16, &e, None).is_none());
    assert!(g.push(17, &e, None).is_none());
    assert!(g.push(19, &e, None).is_none());
    assert!(g.push(20, &e, None).is_none());
}

#[test]
fn zmq_output_reaches_a_subscriber() {
    use crate::output::ZmqServer;
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let mut z = ZmqServer::bind("127.0.0.1:39117", false).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let got = rt.block_on(async {
        use zeromq::{Socket, SocketRecv};
        let mut s = zeromq::SubSocket::new();
        s.connect("tcp://127.0.0.1:39117").await.unwrap();
        s.subscribe("").await.unwrap();
        // a PUB drops what it sends before the subscription arrives: send until one comes
        for _ in 0..100 {
            for _ in 0..4 {
                let f = m.frame;
                let e = m.next_eti(0);
                z.send(f, &e, None);
            }
            if let Ok(Ok(msg)) = tokio::time::timeout(std::time::Duration::from_millis(100), s.recv()).await {
                return Some(msg.into_vec().iter().flat_map(|b| b.iter().copied()).collect::<Vec<u8>>());
            }
        }
        None
    });
    let msg = got.expect("a message");
    assert_eq!(&msg[..4], &[1, 0, 0, 0]);
    let n = i16::from_le_bytes([msg[4], msg[5]]) as usize;
    assert!(magicdab_dab::eti::parse_eti(&msg[12..12 + n]).is_some());
}

/// Counts up in the first bytes of every frame it gives.
struct Counter(u32);

impl SubInput for Counter {
    fn frame(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut v = vec![0u8; len];
        v[..4].copy_from_slice(&self.0.to_be_bytes());
        self.0 += 1;
        Some(v)
    }
}

fn count_of(s: &StreamOut) -> u32 {
    u32::from_be_bytes(s.data[..4].try_into().unwrap())
}

#[test]
fn mot_in_packets_is_signalled_with_data_groups() {
    // the packet component of the config (DSCTy 60) says nothing of data groups: FIG 0/3 still
    // has DG flag 0, as MOT always goes in MSC data groups
    assert!(CFG.contains("data_groups = true\n"));
    let cfg = Config::from_toml(&CFG.replace("data_groups = true\n", "")).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let mut entries = Vec::new();
    for i in 0..250u64 {
        let (fic, _) = m.next(1_764_400_000_000 + i * 24);
        for (ext, _, fig) in figs0(&fic) {
            if ext == 3 {
                entries.extend(fig[2..].chunks(5).map(|e| e.to_vec()));
            }
        }
    }
    assert!(!entries.is_empty(), "FIG 0/3 sent");
    for e in &entries {
        assert_eq!(e[2] & 0x3F, 60, "DSCTy MOT");
        assert_eq!(e[2] & 0x80, 0, "DG flag 0: data groups used ({e:02x?})");
    }
}

/// (extension, C/N flag, the FIG) of every type 0 FIG in a FIC.
fn figs0(fic: &[u8]) -> Vec<(u8, bool, Vec<u8>)> {
    let mut out = Vec::new();
    for fib in fic.chunks(32) {
        let mut p = 0;
        while p < 30 && fib[p] != 0xFF {
            let len = (fib[p] & 0x1F) as usize;
            if fib[p] >> 5 == 0 {
                out.push((fib[p + 1] & 0x1F, fib[p + 1] & 0x80 != 0, fib[p..p + 1 + len].to_vec()));
            }
            p += 1 + len;
        }
    }
    out
}

const THREE: &str = r#"
id = "three"
subch_id = 3
kind = "dabplus"
bitrate = 96
protection = "3-A"
input = { kind = "zmq", uri = "tcp://*:9003" }
"#;

#[test]
fn reconfigures_without_a_gap_on_what_stays() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    m.set_input("one", Box::new(Counter(0)));
    m.set_input("two", Box::new(Counter(0)));
    let mut expect_two = 0u32;
    let mut run = |m: &mut Multiplexer| {
        let frame = m.frame;
        let (fic, streams) = m.next_frame(1_764_400_000_000 + frame * 24);
        let two = streams.iter().find(|s| s.subch_id == 2).expect("the sub-channel that stays is in every frame");
        assert_eq!((two.sad, count_of(two)), (78, expect_two), "frame {frame}");
        expect_two += 1;
        (frame, fic, streams)
    };
    for _ in 0..10 {
        run(&mut m);
    }
    // "one" goes, "three" comes into its place, "two" and the guide stay
    let mut next = cfg.muxes[0].clone();
    next.subchannels.retain(|s| s.id != "one");
    next.services.retain(|s| s.id != "one");
    next.linkage_sets.clear();
    next.subchannels.push(toml::from_str(THREE).unwrap());
    let mut svc = next.services[0].clone();
    svc.id = "three".into();
    svc.sid = dabforge_config::Hex(0x3103);
    svc.label = "Station Three".into();
    svc.short_label = "Three".into();
    svc.components[0].subchannel = "three".into();
    next.services.push(svc);
    let change = m.reconfigure(&next, vec![("three".into(), Box::new(Counter(1000)))]).unwrap();
    assert_eq!(
        (change.kept.as_slice(), change.begin.as_slice(), change.end.as_slice(), change.repacked),
        (&["two".to_string(), "spi".to_string()][..], &["three".to_string()][..], &["one".to_string()][..], false)
    );
    assert!((244..=247).contains(&change.in_frames), "{}", change.in_frames);
    let at = 10 + change.in_frames;
    assert_eq!(at % 4, 0, "applies at the first frame of a transmission frame");
    assert!(m.reconfigure(&next, Vec::new()).is_err(), "one at a time");
    let mut next_mci = std::collections::BTreeMap::new();
    while m.frame < at {
        let (frame, fic, streams) = run(&mut m);
        let figs = figs0(&fic);
        if frame % 4 == 0 {
            let f = &figs[0].2;
            assert_eq!((figs[0].0, f.len(), f[4] >> 6, f[6]), (0, 7, 3, (at % 250) as u8), "FIG 0/0 announces the change");
        }
        for (ext, next, _) in &figs {
            if *next {
                *next_mci.entry(*ext).or_insert(0) += 1;
            }
        }
        // the one that ends: in the frames until 15 before the change
        assert_eq!(streams.iter().any(|s| s.subch_id == 1), frame + 15 < at, "frame {frame}");
        assert!(!streams.iter().any(|s| s.subch_id == 3));
    }
    for ext in [1, 2, 3, 8] {
        assert!(next_mci.get(&ext).copied().unwrap_or(0) >= 3, "the next FIG 0/{ext}: {next_mci:?}");
    }
    assert!(m.reconfiguring());
    let (frame, fic, streams) = run(&mut m);
    assert!(!m.reconfiguring());
    assert_eq!(frame, at);
    let figs = figs0(&fic);
    assert_eq!((figs[0].2.len(), figs[0].2[4] >> 6), (6, 0), "FIG 0/0 of the new configuration");
    assert!(figs.iter().all(|(_, next, _)| !next));
    let three = streams.iter().find(|s| s.subch_id == 3).unwrap();
    assert_eq!((three.sad, count_of(three)), (0, 1000), "the new one: in the place that got free, from its first frame");
    assert!(!streams.iter().any(|s| s.subch_id == 1));
    for _ in 0..20 {
        run(&mut m);
    }
    let e = decode(&mut m, 300);
    let mut sids: Vec<u32> = e.services.keys().copied().collect();
    sids.sort();
    assert_eq!(sids, [0x3102, 0x3103, 0xE2300001]);
    assert_eq!((e.subchannels[&3].start, e.subchannels[&2].start), (0, 78));
    assert!(!e.subchannels.contains_key(&1));
}

#[test]
fn names_change_at_once() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    m.set_input("one", Box::new(Counter(0)));
    m.next_frame(0);
    let mut next = cfg.muxes[0].clone();
    next.services[1].label = "Another Name".into();
    next.services[0].pty = Some(3);
    let change = m.reconfigure(&next, Vec::new()).unwrap();
    assert_eq!((change.in_frames, change.begin.len(), change.end.len()), (0, 0, 0));
    assert!(!m.reconfiguring());
    let (_, streams) = m.next_frame(24);
    assert_eq!(count_of(&streams[0]), 1, "the inputs stay");
    assert_eq!(m.plan.services[1].label, "Another Name");
}

#[test]
fn room_in_pieces_packs_the_mux_anew() {
    let sub = |id: &str, n: u8, bitrate: u32| -> dabforge_config::Subchannel {
        toml::from_str(&THREE.replace("three", id).replace("subch_id = 3", &format!("subch_id = {n}")).replace("bitrate = 96", &format!("bitrate = {bitrate}"))).unwrap()
    };
    let mut m = Config::from_toml(CFG).unwrap().muxes.remove(0);
    m.services.clear();
    m.linkage_sets.clear();
    m.subchannels = (0..6).map(|n| sub(&format!("s{n}"), n, 192)).collect();
    let first = plan(&m).unwrap();
    assert_eq!(first.subs.iter().map(|s| s.start).collect::<Vec<_>>(), [0, 144, 288, 432, 576, 720]);
    // one goes, a smaller one comes: into its place, the others stay
    let mut one = m.clone();
    one.subchannels.remove(1);
    one.subchannels.push(sub("new", 9, 96));
    let (p, repacked) = plan_after(&one, Some(&first)).unwrap();
    assert!(!repacked);
    assert_eq!(p.subs.iter().map(|s| (s.id.as_str(), s.start)).collect::<Vec<_>>(), [("s0", 0), ("new", 144), ("s2", 288), ("s3", 432), ("s4", 576), ("s5", 720)]);
    // two go, one of twice the size comes: no piece holds it
    let mut two = m.clone();
    two.subchannels.retain(|s| s.id != "s1" && s.id != "s3");
    two.subchannels.push(sub("big", 9, 384));
    let (p, repacked) = plan_after(&two, Some(&first)).unwrap();
    assert!(repacked);
    assert_eq!(p.subs.iter().map(|s| (s.id.as_str(), s.start)).collect::<Vec<_>>(), [("s0", 0), ("s2", 144), ("s4", 288), ("s5", 432), ("big", 576)]);
}

#[test]
fn a_full_queue_drops_whole_superframes() {
    use crate::input::{queue_of, QueueInput};
    let q = queue_of(10, 5, 5);
    let mut inp = QueueInput(q.clone());
    let push = |n: u8| q.lock().push(vec![n; 3]);
    // nothing until five are there, then in order
    for n in 0..4 {
        push(n);
        assert!(inp.frame(3).is_none());
    }
    // four frames were not given: back in after the fifth
    push(4);
    assert!(inp.frame(3).is_none());
    assert_eq!(inp.frame(3).unwrap()[0], 0);
    // the sender runs ahead: five go at once, the phase of what follows stays
    for n in 5..15 {
        push(n);
    }
    let dropped = q.lock().dropped;
    assert_eq!((dropped, inp.buffered()), (5, 9));
    assert_eq!(inp.frame(3).unwrap()[0], 6);
    assert_eq!(inp.dropped(), 5);
}

#[test]
fn announcements_of_one_cluster_go_as_one_switch() {
    let t0 = Instant::now();
    let ann = |cluster: u8, bit: u16, subch_id: u8, secs: u64| Announcement { cluster, flags: 1 << bit, subch_id, until: t0 + Duration::from_secs(secs), ended_at: None };
    // traffic and news in cluster 1 on one station, an alarm on another
    let mut list = vec![ann(1, 1, 4, 60), ann(1, 4, 4, 120), ann(255, 0, 2, 30)];
    let on = switches(&mut list, t0);
    assert_eq!(on.iter().map(|s| (s.cluster, s.flags, s.subch_id)).collect::<Vec<_>>(), [(1, 0b1_0010, 4), (255, 1, 2)]);
    // traffic stopped by hand: news goes on alone
    list[0].ended_at = Some(t0);
    assert_eq!(switches(&mut list, t0)[0].flags, 0b1_0000);
    // the alarm and news past their time: sent as ended for a few seconds, then gone
    let later = t0 + Duration::from_secs(121);
    let ended = switches(&mut list, later);
    assert_eq!(ended.iter().map(|s| (s.cluster, s.flags)).collect::<Vec<_>>(), [(1, 0), (255, 0)]);
    assert!(switches(&mut list, later + Duration::from_secs(4)).is_empty() && list.is_empty());
    // a type started on another station takes the cluster there
    let mut list = vec![ann(1, 1, 4, 60), ann(1, 5, 7, 60)];
    assert_eq!(switches(&mut list, t0).iter().map(|s| (s.flags, s.subch_id)).collect::<Vec<_>>(), [(0b10_0010, 7)]);
}

#[test]
fn linking_and_frequencies_come_every_four_seconds() {
    let cfg = Config::from_toml(CFG).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    let mut at: std::collections::BTreeMap<u8, Vec<u64>> = Default::default();
    for i in 0..1000u64 {
        let (fic, _) = m.next(1_764_400_000_000 + i * 24);
        for (ext, _, _) in figs0(&fic) {
            if matches!(ext, 6 | 21 | 24) {
                at.entry(ext).or_default().push(i);
            }
        }
    }
    for ext in [6u8, 21, 24] {
        let frames = &at[&ext];
        let longest = frames.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0).max(frames[0]);
        assert!(longest * 24 <= 4_200, "FIG 0/{ext}: {} ms between", longest * 24);
    }
}

/// A full multiplex: 21 stations with slideshow and a packet data service. Its MCI alone takes most
/// of the FIC.
fn full_mux() -> String {
    let mut t = String::from("[[mux]]\nid = \"full\"\neid = \"0x5001\"\necc = \"0xE0\"\nlabel = \"Full Mux\"\nshort_label = \"Full\"\n");
    for i in 0..21 {
        t += &format!(
            "\n[[mux.service]]\nid = \"s{i}\"\nsid = \"0x5{:03X}\"\nlabel = \"Station {i:02}\"\nshort_label = \"St{i:02}\"\npty = 10\n[[mux.service.component]]\nsubchannel = \"c{i}\"\nuser_apps = [\"slideshow\"]\n",
            0xF00 + i
        );
        t += &format!("\n[[mux.subchannel]]\nid = \"c{i}\"\nsubch_id = {i}\nkind = \"dabplus\"\nbitrate = 48\nprotection = \"3-A\"\ninput = {{ kind = \"zmq\", uri = \"tcp://*:{}\" }}\n", 9100 + i);
    }
    t += "\n[[mux.service]]\nid = \"spi\"\nsid = \"0xE0500101\"\nlabel = \"Programme Guide\"\nshort_label = \"Guide\"\n[[mux.service.component]]\nsubchannel = \"spi\"\nuser_apps = [\"spi\"]\ndata_type = 60\npacket_address = 1\ndata_groups = true\n";
    t += "\n[[mux.subchannel]]\nid = \"spi\"\nsubch_id = 30\nkind = \"enhanced_packet\"\nbitrate = 16\nprotection = \"3-A\"\ninput = { kind = \"file\", path = \"/dev/null\" }\n";
    t
}

#[test]
fn a_full_multiplex_still_sends_its_labels() {
    let cfg = Config::from_toml(&full_mux()).unwrap();
    let mut m = Multiplexer::new(&cfg.muxes[0]).unwrap();
    // 3 s: labels, ECC and programme types each have their turn more than once
    let mut labels = std::collections::BTreeSet::new();
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..125u64 {
        let (fic, _) = m.next(1_764_400_000_000 + i * 24);
        for fib in fic.chunks(32) {
            let mut p = 0;
            while p < 30 && fib[p] != 0xFF {
                let t = fib[p] >> 5;
                let len = (fib[p] & 0x1F) as usize;
                if t == 0 {
                    seen.insert(format!("0/{}", fib[p + 1] & 0x1F));
                } else if t == 1 && fib[p + 1] & 0x07 == 1 {
                    labels.insert(u16::from_be_bytes([fib[p + 2], fib[p + 3]]));
                }
                p += 1 + len;
            }
        }
    }
    assert_eq!(labels.len(), 21, "station labels sent: {labels:X?}");
    for k in ["0/9", "0/17", "0/13", "0/10"] {
        assert!(seen.contains(k), "FIG {k} missing: {seen:?}");
    }
}

#[test]
fn a_sub_channel_that_only_moves_keeps_its_input() {
    // the room is in pieces: a bigger sub-channel comes and every one moves to a new place; the
    // ones that did not change get no new input and must go on with the one they had
    let sub = |id: &str, n: u8, bitrate: u32| -> dabforge_config::Subchannel {
        toml::from_str(&THREE.replace("three", id).replace("subch_id = 3", &format!("subch_id = {n}")).replace("bitrate = 96", &format!("bitrate = {bitrate}"))).unwrap()
    };
    let mut m = Config::from_toml(CFG).unwrap().muxes.remove(0);
    m.services.clear();
    m.linkage_sets.clear();
    m.subchannels = (0..6).map(|n| sub(&format!("s{n}"), n, 192)).collect();
    let mut mux = Multiplexer::new(&m).unwrap();
    for n in 0..6 {
        mux.set_input(&format!("s{n}"), Box::new(Counter(n * 10_000)));
    }
    for _ in 0..5 {
        let frame = mux.frame;
        mux.next_frame(1_764_400_000_000 + frame * 24);
    }
    let mut two = m.clone();
    two.subchannels.retain(|s| s.id != "s1" && s.id != "s3");
    two.subchannels.push(sub("big", 9, 384));
    let change = mux.reconfigure(&two, vec![("big".into(), Box::new(Counter(90_000)))]).unwrap();
    assert!(change.repacked);
    while mux.reconfiguring() {
        let frame = mux.frame;
        mux.next_frame(1_764_400_000_000 + frame * 24);
    }
    for _ in 0..3 {
        let frame = mux.frame;
        let (_, streams) = mux.next_frame(1_764_400_000_000 + frame * 24);
        for (id, base) in [(0u8, 0u32), (2, 20_000), (4, 40_000), (5, 50_000), (9, 90_000)] {
            let s = streams.iter().find(|s| s.subch_id == id).unwrap_or_else(|| panic!("sub-channel {id} in the frame"));
            assert!(count_of(s) >= base && count_of(s) < base + 10_000, "sub-channel {id} carries its own input after the move: {}", count_of(s));
        }
    }
}

#[test]
fn fig_0_9_names_the_country_of_stations_of_other_countries() {
    let mut m = Config::from_toml(CFG).unwrap().muxes.remove(0);
    let ens = m.ecc.0 as u8;
    let foreign = if ens == 0xE0 { 0xE1 } else { 0xE0 };
    // the first service of another country, the rest of the ensemble's
    m.services[0].ecc = Some(dabforge_config::Hex(u32::from(foreign)));
    let p = plan(&m).unwrap();
    let f = crate::fig::fig0_9(&p, 0);
    // header 2 bytes, then ext flag + LTO, ECC, table, and one sub-field: 1 service, its ECC, its SId
    assert_eq!(f[0] & 0x1F, 4 + 4, "length of the data field");
    assert_eq!(f[2] & 0x80, 0x80, "the extended field is there");
    assert_eq!((f[3], f[5] >> 6, f[6]), (ens, 1, foreign));
    assert_eq!(u16::from_be_bytes([f[7], f[8]]) as u32, p.services[0].sid);
    // none of another country: no extended field
    m.services[0].ecc = None;
    let f = crate::fig::fig0_9(&plan(&m).unwrap(), 0);
    assert_eq!((f[0] & 0x1F, f[2] & 0x80), (4, 0));
}

#[test]
fn the_experimental_carousel_sends_every_country_in_turn() {
    let m = Config::from_toml(CFG).unwrap().muxes.remove(0);
    let mut p = plan(&m).unwrap();
    let ens = p.ecc;
    let foreign: u8 = if ens == 0xE0 { 0xE1 } else { 0xE0 };
    // twelve programme services of another country: nine fit one FIG 0/9
    let first = p.services.iter().find(|s| !s.data).cloned().expect("a programme service");
    p.services = (0..12u32)
        .map(|i| {
            let mut s = first.clone();
            s.sid = 0x7000 + i;
            s.ecc = Some(foreign);
            s
        })
        .collect();
    let sids_of = |f: &[u8]| -> Vec<u16> {
        let mut out = Vec::new();
        let mut q = 5;
        while q + 2 <= f.len() {
            let n = (f[q] >> 6) as usize;
            q += 2;
            for k in 0..n {
                out.push(u16::from_be_bytes([f[q + 2 * k], f[q + 2 * k + 1]]));
            }
            q += 2 * n;
        }
        out
    };
    // standard: the same nine every time
    assert_eq!(sids_of(&crate::fig::fig0_9(&p, 0)).len(), 9);
    assert_eq!(sids_of(&crate::fig::fig0_9(&p, 1)), sids_of(&crate::fig::fig0_9(&p, 0)));
    // carousel: nine, then the other three, each FIG 0/9 with the ensemble's ECC
    p.fig0_9_carousel = true;
    let (a, b) = (crate::fig::fig0_9(&p, 0), crate::fig::fig0_9(&p, 1));
    assert_eq!((sids_of(&a).len(), sids_of(&b).len(), a[3], b[3]), (9, 3, ens, ens));
    assert_eq!(sids_of(&crate::fig::fig0_9(&p, 2)), sids_of(&a));
}
