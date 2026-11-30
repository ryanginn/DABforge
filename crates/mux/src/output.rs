//! EDI over TCP, server side: every client gets the frames from the moment it connects; a client that
//! cannot keep up (1 s of frames queued) is dropped. While nothing is sent (the output is held) a
//! client that hangs up is let go as well: without that every receiver that gives up waiting and
//! connects anew would leave a connection behind.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub addr: SocketAddr,
    pub since: Instant,
    /// bytes written to it so far
    pub bytes: Arc<std::sync::atomic::AtomicU64>,
}

struct Client {
    info: ClientInfo,
    tx: SyncSender<Arc<Vec<u8>>>,
    /// its connection has ended
    gone: Arc<AtomicBool>,
}

/// Whether the other side has closed the connection, looked at while there is nothing to send.
/// What a client sends is read and left aside: an EDI output takes nothing in.
fn hung_up(s: &mut TcpStream) -> bool {
    if s.set_nonblocking(true).is_err() {
        return true;
    }
    let mut aside = [0u8; 256];
    let gone = loop {
        match s.read(&mut aside) {
            Ok(0) => break true,
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break false,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break true,
        }
    };
    gone || s.set_nonblocking(false).is_err()
}

/// Closes when it is dropped: the address is free again a moment later, the clients are let go.
#[derive(Default)]
pub struct TcpServer {
    clients: Arc<Mutex<Vec<Client>>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for TcpServer {
    fn drop(&mut self) {
        self.closed.store(true, std::sync::atomic::Ordering::Relaxed);
        self.clients.lock().clear();
    }
}

impl TcpServer {
    pub fn bind(listen: &str) -> std::io::Result<TcpServer> {
        let l = TcpListener::bind(listen)?;
        l.set_nonblocking(true)?;
        let server = TcpServer::default();
        let (clients, closed) = (server.clients.clone(), server.closed.clone());
        let name = format!("edi-out {listen}");
        std::thread::Builder::new().name(name).spawn(move || {
            while !closed.load(std::sync::atomic::Ordering::Relaxed) {
                let s = match l.accept() {
                    Ok((s, _)) => s,
                    Err(e) => {
                        std::thread::sleep(Duration::from_millis(if e.kind() == std::io::ErrorKind::WouldBlock { 50 } else { 500 }));
                        continue;
                    }
                };
                let _ = s.set_nonblocking(false);
                let Ok(addr) = s.peer_addr() else { continue };
                let _ = s.set_nodelay(true);
                let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
                let (tx, rx) = sync_channel::<Arc<Vec<u8>>>(42);
                let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
                let gone = Arc::new(AtomicBool::new(false));
                clients.lock().push(Client { info: ClientInfo { addr, since: Instant::now(), bytes: bytes.clone() }, tx, gone: gone.clone() });
                let mut s: TcpStream = s;
                std::thread::spawn(move || {
                    loop {
                        match rx.recv_timeout(Duration::from_secs(1)) {
                            Ok(f) => {
                                if s.write_all(&f).is_err() {
                                    break;
                                }
                                bytes.fetch_add(f.len() as u64, Ordering::Relaxed);
                            }
                            // nothing to send for a second: is it still there?
                            Err(RecvTimeoutError::Timeout) => {
                                if hung_up(&mut s) {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    gone.store(true, Ordering::Relaxed);
                });
            }
        })?;
        Ok(server)
    }

    pub fn send(&self, frame: Vec<u8>) {
        let f = Arc::new(frame);
        self.clients.lock().retain(|c| {
            !c.gone.load(Ordering::Relaxed)
                && match c.tx.try_send(f.clone()) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
                }
        });
    }

    /// Who is connected now. Those whose connection has ended are forgotten here too, so the list
    /// is right while nothing is sent.
    pub fn clients(&self) -> Vec<ClientInfo> {
        let mut clients = self.clients.lock();
        clients.retain(|c| !c.gone.load(Ordering::Relaxed));
        clients.iter().map(|c| c.info.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server on a port of this machine that is free now.
    fn server() -> (TcpServer, SocketAddr) {
        for _ in 0..20 {
            let addr = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a free port");
            if let Ok(s) = TcpServer::bind(&addr.to_string()) {
                return (s, addr);
            }
        }
        panic!("no free port");
    }

    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(6);
        while Instant::now() < until {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    #[test]
    fn a_client_that_hangs_up_while_nothing_is_sent_is_let_go() {
        let (server, addr) = server();
        let stays = TcpStream::connect(addr).unwrap();
        let leaves = TcpStream::connect(addr).unwrap();
        assert!(wait_for(|| server.clients().len() == 2), "both are connected");
        // the output is held: no frame goes out, and one receiver gives up
        drop(leaves);
        assert!(wait_for(|| server.clients().len() == 1), "the one that hung up is forgotten without a frame being sent");
        assert_eq!(server.clients()[0].addr, stays.local_addr().unwrap());
        // the one that stayed gets the frames when they flow again
        server.send(vec![7u8; 100]);
        let mut got = [0u8; 100];
        let mut stays = stays;
        stays.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stays.read_exact(&mut got).unwrap();
        assert_eq!(got, [7u8; 100]);
        assert!(wait_for(|| server.clients()[0].bytes.load(Ordering::Relaxed) == 100));
    }
}

/// ETI over ZeroMQ as ODR-DabMux sends it (its `zmq+tcp://` output), read by odr-dabmod and EasyDAB:
/// a PUB socket, four ETI frames per message (one mode I transmission frame, starting at a CIF count
/// that is a multiple of four), each without its padding. Header: version (u32, 1) and the four
/// frame lengths (i16), little-endian as ODR-DabMux writes its struct on x86 and ARM; then the frames
/// and, with `metadata`, ODR's metadata items (UTCO, EDI time, DLFC and a separator per frame).
pub struct ZmqServer {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    group: ZmqGroup,
    clients: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

pub const ZMQ_FRAMES: usize = 4;

/// One ZMQ message of ODR-DabMux: the header, the frames, the metadata.
pub fn zmq_message(frames: &[Vec<u8>], meta: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(4 + 2 * ZMQ_FRAMES + frames.iter().map(Vec::len).sum::<usize>() + meta.len());
    m.extend_from_slice(&1u32.to_le_bytes());
    for i in 0..ZMQ_FRAMES {
        let n = frames.get(i).map_or(-1, |f| f.len() as i16);
        m.extend_from_slice(&n.to_le_bytes());
    }
    for f in frames {
        m.extend_from_slice(f);
    }
    m.extend_from_slice(meta);
    m
}

fn meta_item(out: &mut Vec<u8>, id: u8, value: &[u8]) {
    out.push(id);
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value);
}

/// "tcp://*:9100", "zmq+tcp://*:9100" or "0.0.0.0:9100" as a ZeroMQ endpoint to bind.
pub fn zmq_endpoint(bind: &str) -> String {
    let b = bind.strip_prefix("zmq+").unwrap_or(bind);
    let b = if b.contains("://") { b.to_string() } else { format!("tcp://{b}") };
    b.replace("://*", "://0.0.0.0")
}

/// Gathers frames into ZMQ messages: four in a row, the first at a frame number that is a multiple
/// of four.
#[derive(Default)]
pub struct ZmqGroup {
    pub metadata: bool,
    frames: Vec<Vec<u8>>,
    meta: Vec<u8>,
    next: Option<u64>,
}

impl ZmqGroup {
    pub fn new(metadata: bool) -> Self {
        Self { metadata, ..Default::default() }
    }

    /// One ETI frame (padded or not) with its frame number and TIST (UTCO, EDI seconds, TSTA); gives
    /// the message when it is complete.
    pub fn push(&mut self, frame: u64, eti: &[u8], tist: Option<(u8, u32, u32)>) -> Option<Vec<u8>> {
        if self.next != Some(frame) {
            self.reset();
        }
        self.next = Some(frame + 1);
        if self.frames.is_empty() && frame % ZMQ_FRAMES as u64 != 0 {
            return None;
        }
        self.frames.push(eti[..crate::framing::eti_len(eti)].to_vec());
        if self.metadata {
            if let Some((utco, secs, _)) = tist {
                meta_item(&mut self.meta, 1, &i16::from(utco).to_be_bytes());
                meta_item(&mut self.meta, 2, &secs.to_be_bytes());
                meta_item(&mut self.meta, 3, &((frame % 5000) as u16).to_be_bytes());
            }
            meta_item(&mut self.meta, 0, &[]);
        }
        if self.frames.len() < ZMQ_FRAMES {
            return None;
        }
        let m = zmq_message(&self.frames, &self.meta);
        self.frames.clear();
        self.meta.clear();
        Some(m)
    }

    /// Drop a message begun (output held, frames skipped).
    pub fn reset(&mut self) {
        self.frames.clear();
        self.meta.clear();
        self.next = None;
    }
}

impl ZmqServer {
    pub fn bind(bind: &str, metadata: bool) -> std::io::Result<ZmqServer> {
        let ep = zmq_endpoint(bind);
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let clients = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = clients.clone();
        std::thread::Builder::new().name(format!("zmq-out {ep}")).spawn(move || {
            rt.block_on(async move {
                use zeromq::{Socket, SocketEvent, SocketSend};
                let mut s = zeromq::PubSocket::new();
                let mut events = s.monitor();
                if let Err(e) = s.bind(&ep).await {
                    let _ = ready_tx.send(Err(format!("ZMQ output {ep}: {e}")));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                let mut n = 0usize;
                while let Some(m) = rx.recv().await {
                    // a subscriber that cannot keep up loses messages, as with a ZeroMQ PUB
                    let _ = s.send(m.into()).await;
                    // who came and who went since the last message
                    while let Ok(ev) = events.try_recv() {
                        match ev {
                            SocketEvent::Accepted(..) => n += 1,
                            SocketEvent::Disconnected(..) => n = n.saturating_sub(1),
                            _ => {}
                        }
                        count.store(n, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            })
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(ZmqServer { tx, group: ZmqGroup::new(metadata), clients }),
            Ok(Err(e)) => Err(std::io::Error::other(e)),
            Err(_) => Err(std::io::Error::other("ZMQ output thread ended")),
        }
    }

    /// One ETI frame with its frame number and TIST; the mux never waits for the socket.
    pub fn send(&mut self, frame: u64, eti: &[u8], tist: Option<(u8, u32, u32)>) {
        if let Some(m) = self.group.push(frame, eti, tist) {
            let _ = self.tx.try_send(m);
        }
    }

    pub fn reset(&mut self) {
        self.group.reset();
    }

    /// How many modulators are connected now.
    pub fn clients(&self) -> usize {
        self.clients.load(std::sync::atomic::Ordering::Relaxed)
    }
}
