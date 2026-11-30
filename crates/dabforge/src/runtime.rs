//! Everything that runs for a config: muxes, encoders, the programmes of their PAD, the links to
//! partners, the monitors, the receiver beside. A changed config is applied while it all runs:
//! what did not change is taken over as it is and plays on, the rest is started, changed in its
//! place or ended.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use dabforge_config::Config;
use dabforge_exchange::Feed;
use dabforge_monitor::Monitor;
use dabforge_mux::input::SharedQueue;
use parking_lot::Mutex;

use crate::encoders::SourceRt;
use crate::exchange::{ExchangeRt, Guides};
use crate::muxrt::MuxRt;
use crate::outputs::OutputRt;
use crate::preview::PreviewRt;

/// The queues that take the same frames: every sub-channel that carries an encoder output or a
/// station of a partner has its own.
pub type Fanout = Arc<Mutex<Vec<SharedQueue>>>;

/// What is found out while a config is started or applied: who takes what, and what went wrong.
#[derive(Default)]
pub struct Wiring {
    /// the queues that take each encoder output ("source/output")
    pub encoded: HashMap<String, Vec<SharedQueue>>,
    /// the queues that take each station of a partner, by its id
    pub taken: HashMap<String, Vec<SharedQueue>>,
    pub guides: Guides,
    pub problems: Vec<String>,
}

impl Wiring {
    pub fn problem(&mut self, text: String) {
        eprintln!("{text}");
        self.problems.push(text);
    }
}

/// What ends once the receivers have followed a change: until then the stations that go off
/// still play.
#[derive(Default)]
pub struct Later {
    frames: u64,
    jobs: Vec<Box<dyn FnOnce() + Send>>,
}

impl Later {
    pub fn push(&mut self, job: impl FnOnce() + Send + 'static) {
        self.jobs.push(Box::new(job));
    }

    /// A mux applies its change in so many frames.
    pub fn after_frames(&mut self, n: u64) {
        self.frames = self.frames.max(n);
    }

    fn run(self) {
        if self.jobs.is_empty() {
            return;
        }
        if self.frames == 0 {
            for j in self.jobs {
                j();
            }
            return;
        }
        let wait = Duration::from_millis(self.frames * 24 + 500);
        let _ = std::thread::Builder::new().name("after-change".into()).spawn(move || {
            std::thread::sleep(wait);
            for j in self.jobs {
                j();
            }
        });
    }
}

/// Binds again for a moment when the address is still held: what had it is just ending.
pub fn retry_bind<T>(mut bind: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        match bind() {
            Err(e) if tries < 15 && (e.kind() == std::io::ErrorKind::AddrInUse || e.to_string().contains("in use")) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// What runs now.
pub struct Running {
    /// the config that runs (stations lowered to sources, sub-channels and services)
    pub config: Config,
    /// the same with what was added for watching the muxes run here
    run_cfg: Config,
    /// what each monitor watches: those of the config, then the muxes run here
    pub monitor_cfgs: Vec<dabforge_config::MonitorCfg>,
    /// which of them were added for a mux run here (not in the config)
    pub monitor_own: Vec<bool>,
    pub monitors: Vec<Arc<Monitor>>,
    /// MagicDAB beside DABforge, shown under /listen/
    pub listen: Option<crate::listen::Listen>,
    /// (its channel, EDI address, mux) of what it is told to receive
    pub listen_maps: Vec<(String, String, String)>,
    preview: Option<PreviewRt>,
    pub outputs: Vec<OutputRt>,
    pub muxes: Vec<MuxRt>,
    pub sources: Vec<SourceRt>,
    /// stations to and from partners
    pub exchange: ExchangeRt,
    /// what partners' muxes say in their guides about the stations taken from them
    pub guides: Guides,
    /// who takes each encoder output
    fanouts: HashMap<String, Fanout>,
    /// what goes to partners of each encoder output
    feeds: HashMap<String, Feed>,
    /// who takes each station of a partner
    taken: HashMap<String, Fanout>,
    silence_db: f32,
}

/// What applying a config did.
#[derive(Debug, Default, serde::Serialize)]
pub struct Report {
    /// what happens on air, in words
    pub lines: Vec<String>,
    /// what could not be started
    pub problems: Vec<String>,
    /// seconds until the muxes have moved to it (receivers are told ahead)
    pub in_s: u32,
}

/// The queues in `list` are read from now on; those of `fan` that are not in it, until `later`.
fn rewire(fan: &Fanout, list: &[SharedQueue], later: &mut Later) {
    let mut g = fan.lock();
    for q in list {
        if !g.iter().any(|x| Arc::ptr_eq(x, q)) {
            g.push(q.clone());
        }
    }
    if g.iter().any(|x| !list.iter().any(|q| Arc::ptr_eq(x, q))) {
        let (fan, list) = (fan.clone(), list.to_vec());
        later.push(move || fan.lock().retain(|x| list.iter().any(|q| Arc::ptr_eq(x, q))));
    }
}

impl Running {
    /// Whether a mux is still telling receivers about the last change.
    pub fn changing(&self) -> Option<u32> {
        self.muxes.iter().filter_map(|m| m.changing()).max()
    }

    /// The mux `id` as it is meant to be on air now: the config without the services that are
    /// off the list for a reason known here (switched off, silent, nothing from the partner).
    pub fn planned(&self, id: &str) -> Option<dabforge_config::Mux> {
        let mut m = self.config.muxes.iter().find(|x| x.id == id)?.clone();
        if let Some(rt) = self.muxes.iter().find(|r| r.id == id) {
            let hidden = rt.hidden.lock();
            m.services.retain(|s| !hidden.contains(&s.sid.0));
        }
        Some(m)
    }

    /// Everything ends (the program starts again or stops).
    pub fn stop_all(&self) {
        for m in &self.muxes {
            m.stop();
        }
        for s in &self.sources {
            s.stop();
        }
        for o in &self.outputs {
            o.stop();
        }
        self.exchange.stop();
        if let Some(p) = &self.preview {
            p.stop();
        }
    }

    /// Starts what `cfg` (stations lowered) asks for. With `prev`, what runs already: every part
    /// of it that `cfg` leaves as it is goes on untouched, the others are changed in their place
    /// where that can be done, started or ended.
    pub fn start(prev: Option<&Running>, cfg: &Config) -> (Running, Report) {
        let silence_db = cfg.alerts.as_ref().map(|a| a.silence_db).unwrap_or(-50.0);
        let (run_cfg, wanted_monitors, wanted_own) = crate::watch::with_own_muxes(cfg, prev.map(|p| &p.run_cfg));
        let mut w = Wiring { guides: prev.map(|p| p.guides.clone()).unwrap_or_default(), ..Default::default() };
        let mut later = Later::default();
        let mut lines = Vec::new();

        // muxes that are no longer run go first: their addresses are free for the others
        if let Some(p) = prev {
            for rt in &p.muxes {
                if !run_cfg.muxes.iter().any(|m| m.active && m.id == rt.id) {
                    rt.stop();
                    lines.push(format!("{}: stopped", rt.config().label));
                }
            }
        }

        let outputs = crate::outputs::start(cfg, prev.map(|p| p.outputs.as_slice()).unwrap_or_default(), &mut w, &mut later, &mut lines);

        let mut muxes = Vec::new();
        for m in run_cfg.muxes.iter().filter(|m| m.active) {
            match prev.and_then(|p| p.muxes.iter().find(|r| r.id == m.id)) {
                Some(rt) => muxes.push(rt.change(m, &mut w, &mut later, &mut lines)),
                None => match crate::muxrt::start(m, &mut w) {
                    Ok(rt) => {
                        if prev.is_some() {
                            lines.push(format!("{}: started", m.label));
                        }
                        muxes.push(rt);
                    }
                    Err(e) => w.problem(format!("mux {}: {e}", m.id)),
                },
            }
        }

        // who takes what: every encoder output that is made here, every station of a partner
        let mut fanouts = HashMap::new();
        let mut feeds = HashMap::new();
        for key in crate::outputs::encoded_here(cfg) {
            let fan: Fanout = prev.and_then(|p| p.fanouts.get(&key).cloned()).unwrap_or_default();
            rewire(&fan, w.encoded.get(&key).map(Vec::as_slice).unwrap_or_default(), &mut later);
            fanouts.insert(key.clone(), fan);
            let feed = prev.and_then(|p| p.feeds.get(&key).cloned()).unwrap_or_default();
            feeds.insert(key, feed);
        }
        let mut taken = HashMap::new();
        for t in cfg.partners.iter().flat_map(|p| p.takes.iter()) {
            let fan: Fanout = prev.and_then(|p| p.taken.get(&t.id).cloned()).unwrap_or_default();
            rewire(&fan, w.taken.get(&t.id).map(Vec::as_slice).unwrap_or_default(), &mut later);
            taken.insert(t.id.clone(), fan);
        }
        // guides of stations that are no longer taken
        {
            let mut g = w.guides.by_take.lock();
            let before = g.len();
            g.retain(|id, _| taken.contains_key(id));
            if g.len() != before {
                w.guides.changed.fetch_add(1, Ordering::Relaxed);
            }
        }

        let exchange = crate::exchange::start(cfg, &feeds, &taken, prev.map(|p| &p.exchange), &mut w, &mut later, &mut lines);
        let sources = crate::encoders::start(cfg, &fanouts, &feeds, &outputs, prev.map(|p| p.sources.as_slice()).unwrap_or_default(), &mut w, &mut later, &mut lines);

        // monitors: one that watches the same address goes on
        let (mut monitor_cfgs, mut monitor_own, mut monitors) = (Vec::new(), Vec::new(), Vec::new());
        for (m, own) in wanted_monitors.into_iter().zip(wanted_own) {
            let kept = prev.filter(|p| p.silence_db == silence_db).and_then(|p| p.monitor_cfgs.iter().position(|o| *o == m).map(|i| p.monitors[i].clone()));
            let mon = match kept {
                Some(k) => k,
                None => match Monitor::start(dabforge_monitor::Options { id: m.id.clone(), edi: m.edi.clone(), decode_audio: m.decode_audio, silence_db }) {
                    Ok(mon) => {
                        eprintln!("monitor {}: EDI {}", m.id, m.edi);
                        Arc::new(mon)
                    }
                    Err(e) => {
                        w.problem(format!("monitor {}: {e}", m.id));
                        continue;
                    }
                },
            };
            monitor_cfgs.push(m);
            monitor_own.push(own);
            monitors.push(mon);
        }

        let (preview, listen, listen_maps) = crate::preview::start(&run_cfg, prev.and_then(|p| p.preview.as_ref()));

        if let Some(p) = prev {
            if p.config.web.listen != cfg.web.listen {
                lines.push(format!("The web UI moves to {} with the next start of DABforge.", cfg.web.listen));
            }
        }
        let in_s = (later.frames * 24).div_ceil(1000) as u32;
        later.run();
        let run = Running {
            config: cfg.clone(),
            run_cfg,
            monitor_cfgs,
            monitor_own,
            monitors,
            listen,
            listen_maps,
            preview,
            outputs,
            muxes,
            sources,
            exchange,
            guides: w.guides.clone(),
            fanouts,
            feeds,
            taken,
            silence_db,
        };
        (run, Report { lines, problems: w.problems, in_s })
    }
}

/// Once a second, for whatever runs then: which services are on the service list, the silence
/// guards, the silence of the sources for the text of their outputs.
pub fn spawn_housekeeping(app: Arc<crate::server::App>) {
    let _ = std::thread::Builder::new().name("housekeeping".into()).spawn(move || {
        while !app.stop.load(Ordering::Relaxed) {
            let run = app.run();
            crate::muxrt::watch(&run.config, &run.muxes, &run.sources);
            crate::muxrt::guard(&run.config, &run.muxes, &run.sources);
            crate::outputs::link_silence(&run.outputs, &run.sources);
            drop(run);
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}
