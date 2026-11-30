//! Stations to and from other operators, in the forms every DAB multiplexer reads: the encoded
//! sub-channel of a station over EDI (STI-D, as ODR-AudioEnc sends it with `-e`) or ZeroMQ (as it
//! sends it with `-o`), and one service cut out of the EDI of a whole multiplex. No decoding and no
//! encoding again on the way: the frames go through as the encoder made them, PAD included.

pub mod give;
pub mod sti;
pub mod take;

pub use give::{Feed, LinkState, SharedState};
pub use take::Sink;

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;

    use super::*;

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    fn wait(what: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// A superframe of 96 kbps: five frames of 288 bytes, each marked with its place.
    fn superframe(n: u8) -> Vec<u8> {
        (0..5u8).flat_map(|i| std::iter::repeat_n(n.wrapping_mul(5).wrapping_add(i), 288)).collect()
    }

    #[test]
    fn a_station_given_arrives_frame_by_frame() {
        let stop = Arc::new(AtomicBool::new(false));
        let port = free_port();
        let got: Arc<Mutex<Vec<u8>>> = Arc::default();
        let g = got.clone();
        let sink: Sink = Arc::new(move |f, levels| {
            assert_eq!(f.len(), 288);
            assert_eq!(levels, Some((900, 800)));
            g.lock().push(f[0]);
        });
        let (taken, given): (SharedState, SharedState) = Default::default();
        // the one who takes listens, as a mux input does; the one who gives connects
        take::edi_listen(&format!("127.0.0.1:{port}"), vec!["127.0.0.1".into()], 288, sink, taken.clone(), stop.clone()).unwrap();
        let feed = Feed::default();
        give::edi_connect(&format!("127.0.0.1:{port}"), &feed, given.clone(), stop.clone()).unwrap();
        // the first chunks open the connection
        let mut n = 0u8;
        assert!(wait(|| {
            feed.push(&superframe(0), 288, (900, 800));
            given.lock().connected
        }));
        got.lock().clear();
        for _ in 0..4 {
            n += 1;
            feed.push(&superframe(n), 288, (900, 800));
        }
        assert!(wait(|| got.lock().len() >= 20 && got.lock().last() == Some(&24)), "{:?}", taken.lock());
        let g = got.lock().clone();
        assert_eq!(&g[g.len() - 20..], (5..25).collect::<Vec<u8>>());
        let t = taken.lock().clone();
        assert!(t.connected);
        assert_eq!(t.bitrate, Some(96));
        assert!(t.sender.as_deref().is_some_and(|s| s.starts_with("DABforge")));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn frames_of_another_bitrate_are_refused_with_a_reason() {
        let stop = Arc::new(AtomicBool::new(false));
        let port = free_port();
        let count = Arc::new(Mutex::new(0u32));
        let c = count.clone();
        let sink: Sink = Arc::new(move |_, _| *c.lock() += 1);
        let (taken, given): (SharedState, SharedState) = Default::default();
        // 128 kbps is expected here, 96 comes
        take::edi_listen(&format!("127.0.0.1:{port}"), Vec::new(), 384, sink, taken.clone(), stop.clone()).unwrap();
        let feed = Feed::default();
        give::edi_connect(&format!("127.0.0.1:{port}"), &feed, given, stop.clone()).unwrap();
        assert!(wait(|| {
            feed.push(&superframe(1), 288, (0, 0));
            taken.lock().lost > 0
        }));
        assert_eq!(*count.lock(), 0);
        assert!(taken.lock().error.as_deref().is_some_and(|e| e.contains("96 kbps") && e.contains("128 kbps")), "{:?}", taken.lock().error);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn an_address_that_is_not_the_partners_is_turned_away() {
        let stop = Arc::new(AtomicBool::new(false));
        let port = free_port();
        let sink: Sink = Arc::new(|_, _| panic!("nothing may come through"));
        let (taken, given): (SharedState, SharedState) = Default::default();
        take::edi_listen(&format!("127.0.0.1:{port}"), vec!["203.0.113.7".into()], 288, sink, taken.clone(), stop.clone()).unwrap();
        let feed = Feed::default();
        give::edi_connect(&format!("127.0.0.1:{port}"), &feed, given, stop.clone()).unwrap();
        assert!(wait(|| {
            feed.push(&superframe(1), 288, (0, 0));
            taken.lock().error.is_some()
        }));
        assert!(!taken.lock().connected);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn the_zeromq_message_is_the_one_of_the_encoder() {
        let m = give::zmq_audio(&[7; 1440], (258, -2), false);
        assert_eq!(&m[..12], &[1, 0, 1, 0, 0xA0, 0x05, 0, 0, 2, 1, 0xFE, 0xFF]);
        assert_eq!(m.len(), 1452);
    }
}
