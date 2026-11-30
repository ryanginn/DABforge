//! Stations to and from partners while DABforge runs: what is given goes out from its encoder
//! output, what is taken comes into the sub-channels of the muxes that carry it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use dabforge_config::{Config, Give};
use dabforge_exchange::{give, take, Feed, SharedState, Sink};

use crate::runtime::{retry_bind, Fanout, Later, Wiring};
use crate::server::App;

/// A station of ours on its way to a partner's mux.
pub struct GiveRt {
    pub partner: String,
    pub station: String,
    pub state: SharedState,
    made_of: (Give, Vec<String>),
    stop: Arc<AtomicBool>,
}

/// A station of a partner on its way into our muxes.
pub struct TakeRt {
    pub partner: String,
    pub id: String,
    pub state: SharedState,
    /// the sub-channels of muxes run here that carry it
    queues: Fanout,
    /// what it was started with, and whether anything carried it then
    made_of: (dabforge_config::Take, Vec<String>, bool),
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct ExchangeRt {
    pub gives: Vec<Arc<GiveRt>>,
    pub takes: Vec<Arc<TakeRt>>,
}

impl ExchangeRt {
    pub fn stop(&self) {
        for g in &self.gives {
            g.stop.store(true, Ordering::Relaxed);
        }
        for t in &self.takes {
            t.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// What the guides of partners' muxes say about the stations taken from them, by the id of the
/// take; `changed` counts up with every change, for those who build on it.
#[derive(Clone, Default)]
pub struct Guides {
    pub by_take: Arc<parking_lot::Mutex<HashMap<String, take::Guide>>>,
    pub changed: Arc<std::sync::atomic::AtomicU64>,
}

impl Guides {
    /// For the guide of a mux of ours: what was found for its stations that ask for it, by SId,
    /// in the form the guide builder takes what stations publish elsewhere. Our own names stay;
    /// the description and the logos (as PNG) come from their mux.
    pub fn found(&self, doc: &dabforge_config::SpiDoc) -> HashMap<u32, dabforge_content::radiodns::Published> {
        let all = self.by_take.lock();
        let mut out = HashMap::new();
        for s in &doc.services {
            let Some(g) = s.take.as_ref().and_then(|id| all.get(id)) else { continue };
            let logos = g
                .logos
                .iter()
                .filter_map(|(w, h, file)| {
                    // sent as PNG: another kind of picture is written again as one
                    if file.starts_with(&[0x89, b'P', b'N', b'G']) {
                        return Some(((*w, *h), file.clone()));
                    }
                    let img = image::load_from_memory(file).ok()?;
                    let mut png = Vec::new();
                    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
                    Some(((*w, *h), png))
                })
                .collect();
            out.insert(s.sid, dabforge_content::radiodns::Published { from: "their mux".into(), short_name: None, medium_name: None, description: g.description.clone(), logos });
        }
        out
    }
}

/// The links to and from the partners. One that `prev` has with the same settings goes on; a
/// changed one ends and starts anew; what partners no longer get or give ends `later`.
pub fn start(cfg: &Config, feeds: &HashMap<String, Feed>, taken: &HashMap<String, Fanout>, prev: Option<&ExchangeRt>, w: &mut Wiring, later: &mut Later, lines: &mut Vec<String>) -> ExchangeRt {
    let mut out = ExchangeRt::default();
    for p in &cfg.partners {
        for g in &p.gives {
            let made_of = (g.clone(), p.allow.clone());
            let old = prev.and_then(|x| x.gives.iter().find(|o| o.partner == p.id && o.station == g.station));
            if let Some(o) = old.filter(|o| o.made_of == made_of) {
                out.gives.push(o.clone());
                continue;
            }
            if let Some(o) = old {
                o.stop.store(true, Ordering::Relaxed);
                lines.push(format!("{} to {}: the link starts anew", g.station, p.id));
            }
            let Some(feed) = feeds.get(&format!("{}/{}", g.station, Give::output_id(&p.id))) else { continue };
            let state = SharedState::default();
            let stop = Arc::new(AtomicBool::new(false));
            let what = format!("{} to {}", g.station, p.id);
            let started = retry_bind(|| match (&g.to, &g.listen, g.is_zmq()) {
                (Some(to), _, true) => give::zmq_connect(to, false, feed, state.clone(), stop.clone()),
                (Some(to), _, false) => give::edi_connect(to, feed, state.clone(), stop.clone()),
                (None, Some(listen), _) => give::edi_listen(listen, p.allow.clone(), feed, state.clone(), stop.clone()),
                (None, None, _) => Ok(()),
            });
            match started {
                Ok(()) => eprintln!(
                    "exchange: {what}, {} kbps as {} ({})",
                    g.bitrate,
                    if g.is_zmq() { "ZeroMQ" } else { "EDI" },
                    g.to.as_deref().map(|t| format!("to {t}")).or_else(|| g.listen.as_deref().map(|l| format!("they connect to {l}"))).unwrap_or_default()
                ),
                Err(e) => {
                    w.problem(format!("exchange: {what}: {e}"));
                    state.lock().error = Some(e.to_string());
                }
            }
            out.gives.push(Arc::new(GiveRt { partner: p.id.clone(), station: g.station.clone(), state, made_of, stop }));
        }
        for t in &p.takes {
            let Some(queues) = taken.get(&t.id).cloned() else { continue };
            let carried = !queues.lock().is_empty();
            let made_of = (t.clone(), p.allow.clone(), carried);
            let old = prev.and_then(|x| x.takes.iter().find(|o| o.id == t.id));
            if let Some(o) = old.filter(|o| o.made_of == made_of) {
                out.takes.push(o.clone());
                continue;
            }
            if let Some(o) = old {
                o.stop.store(true, Ordering::Relaxed);
                if o.made_of.2 && carried {
                    lines.push(format!("{} from {}: the link starts anew (a gap)", t.id, p.id));
                }
            }
            let state = SharedState::default();
            let stop = Arc::new(AtomicBool::new(false));
            out.takes.push(Arc::new(TakeRt { partner: p.id.clone(), id: t.id.clone(), state: state.clone(), queues: queues.clone(), made_of, stop: stop.clone() }));
            if !carried {
                // nothing listens for a station no mux carries
                continue;
            }
            let frame_len = t.bitrate as usize * 3;
            // without peaks (a service cut out of a mux, plain EDI) the sound is heard here
            let meter = parking_lot::Mutex::new(crate::meter::Meter::new(t.bitrate));
            let sink: Sink = Arc::new(move |frame, levels| {
                let (heard, unknown) = match levels {
                    Some(_) => (None, false),
                    None => {
                        let mut m = meter.lock();
                        (m.push(frame), m.unknown())
                    }
                };
                for q in queues.lock().iter() {
                    let mut g = q.lock();
                    crate::meter::note(&mut g, levels, heard, unknown);
                    g.push(frame.to_vec());
                }
            });
            let what = format!("{} from {}", t.id, p.id);
            let guides = &w.guides;
            let started = retry_bind(|| match (t.protocol(), &t.listen, &t.connect) {
                ("zmq", Some(listen), _) => dabforge_mux::input::spawn_zmq_to(listen, frame_len, stop.clone(), {
                    let (sink, state) = (sink.clone(), state.clone());
                    move |frames, levels| {
                        let mut st = state.lock();
                        st.connected = true;
                        st.frames += frames.len() as u64;
                        st.last = Some(dabforge_monitor::unix_now());
                        st.bitrate = Some((frame_len / 3) as u32);
                        drop(st);
                        for f in frames {
                            sink(&f, Some(levels));
                        }
                    }
                }),
                ("mux", _, Some(to)) => {
                    // their guide's entry of the station, when it is asked for
                    let on_guide: Option<take::OnGuide> = t.spi.then(|| {
                        let (g, id) = (guides.clone(), t.id.clone());
                        Arc::new(move |guide: take::Guide| {
                            eprintln!("exchange: {id}: the guide of their mux has {} logo(s){}", guide.logos.len(), if guide.description.is_some() { " and a description" } else { "" });
                            g.by_take.lock().insert(id.clone(), guide);
                            g.changed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }) as take::OnGuide
                    });
                    take::mux_cut(to, t.their_sid.unwrap_or(t.sid).0, frame_len, sink.clone(), on_guide, state.clone(), stop.clone())
                }
                (_, Some(listen), _) => take::edi_listen(listen, p.allow.clone(), frame_len, sink.clone(), state.clone(), stop.clone()),
                (_, None, Some(to)) => take::edi_connect(to, frame_len, sink.clone(), state.clone(), stop.clone()),
                _ => Ok(()),
            });
            match started {
                Ok(()) => eprintln!(
                    "exchange: {what}, {} kbps ({})",
                    t.bitrate,
                    t.listen.as_deref().map(|l| format!("they connect to {l}")).or_else(|| t.connect.as_deref().map(|c| format!("from {c}"))).unwrap_or_default()
                ),
                Err(e) => {
                    w.problem(format!("exchange: {what}: {e}"));
                    state.lock().error = Some(e.to_string());
                }
            }
        }
    }
    if let Some(x) = prev {
        for o in x.gives.iter().filter(|o| !out.gives.iter().any(|n| n.partner == o.partner && n.station == o.station)) {
            let o = o.clone();
            later.push(move || o.stop.store(true, Ordering::Relaxed));
        }
        for o in x.takes.iter().filter(|o| !out.takes.iter().any(|n| n.id == o.id)) {
            let o = o.clone();
            later.push(move || o.stop.store(true, Ordering::Relaxed));
        }
    }
    out
}

/// How every link to and from the partners is doing.
pub async fn status(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    let run = app.run();
    let x = &run.exchange;
    let gives: Vec<serde_json::Value> = x
        .gives
        .iter()
        .map(|g| {
            let mut v = serde_json::to_value(&*g.state.lock()).unwrap_or_default();
            v["partner"] = g.partner.clone().into();
            v["station"] = g.station.clone().into();
            v
        })
        .collect();
    let takes: Vec<serde_json::Value> = x
        .takes
        .iter()
        .map(|t| {
            let mut v = serde_json::to_value(&*t.state.lock()).unwrap_or_default();
            v["partner"] = t.partner.clone().into();
            v["id"] = t.id.clone().into();
            v["carried"] = t.queues.lock().len().into();
            v
        })
        .collect();
    Json(serde_json::json!({ "now": dabforge_monitor::unix_now(), "gives": gives, "takes": takes }))
}

#[derive(serde::Deserialize)]
pub struct LookReq {
    edi: String,
}

/// The programme services of a mux at an EDI address: for taking one of them without typing its
/// name, SId and bitrate.
pub async fn look(Json(r): Json<LookReq>) -> Json<take::Look> {
    let edi = r.edi.trim().to_string();
    Json(tokio::task::spawn_blocking(move || take::look(&edi, std::time::Duration::from_secs(6))).await.unwrap_or_else(|_| take::Look { error: Some("the look failed".into()), ..Default::default() }))
}
