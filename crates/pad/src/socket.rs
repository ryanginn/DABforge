//! The PAD socket of odr-audioenc (`--pad-socket=<ident>`): odr-audioenc sends a request with the PAD
//! length before every frame to `/tmp/<ident>.padenc` and takes the answer on `/tmp/<ident>.audioenc`.
//! An absolute ident is used as it is; anything else lives in /tmp like with odr-audioenc, so the ident
//! "../padenc/dab" puts both sockets into /padenc (a directory shared between containers).

use std::io::ErrorKind;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::PadEncoder;

const MESSAGE_REQUEST: u8 = 1;
const MESSAGE_PAD_DATA: u8 = 2;

fn paths(ident: &str) -> (PathBuf, PathBuf) {
    let base = if ident.starts_with('/') { PathBuf::from(ident) } else { PathBuf::from("/tmp").join(ident) };
    let with = |ext: &str| {
        let mut p = base.clone().into_os_string();
        p.push(ext);
        PathBuf::from(p)
    };
    (with(".padenc"), with(".audioenc"))
}

/// Answers PAD requests until `stop`; the encoder follows a changed PAD length.
pub fn serve(ident: &str, encoder: Arc<Mutex<PadEncoder>>, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let (own, peer) = paths(ident);
    let _ = std::fs::remove_file(&own);
    let sock = UnixDatagram::bind(&own)?;
    sock.set_read_timeout(Some(Duration::from_millis(240)))?;
    let mut buf = [0u8; 16];
    let mut warned = false;
    while !stop.load(Ordering::Relaxed) {
        let n = match sock.recv(&mut buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e),
        };
        if n < 2 || buf[0] != MESSAGE_REQUEST {
            continue;
        }
        let pad_len = usize::from(buf[1]);
        let pad = {
            let mut enc = encoder.lock();
            if enc.pad_len() != pad_len {
                match PadEncoder::new(pad_len) {
                    Ok(mut fresh) => {
                        if let Some(l) = enc.label() {
                            fresh.set_label(l.clone());
                        }
                        *enc = fresh;
                    }
                    Err(e) => {
                        if !warned {
                            eprintln!("PAD {ident}: {e}");
                            warned = true;
                        }
                        continue;
                    }
                }
            }
            enc.next_pad(Instant::now())
        };
        let mut msg = Vec::with_capacity(pad.len() + 1);
        msg.push(MESSAGE_PAD_DATA);
        msg.extend_from_slice(&pad);
        match sock.send_to(&msg, &peer) {
            Ok(_) => warned = false,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::WouldBlock) => {
                if !warned {
                    eprintln!("PAD {ident}: odr-audioenc not reachable at {}", peer.display());
                    warned = true;
                }
            }
            Err(e) => return Err(e),
        }
    }
    let _ = std::fs::remove_file(&own);
    Ok(())
}
