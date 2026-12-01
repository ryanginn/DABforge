use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    #[default]
    Starting,
    Ok,
    /// AU errors in the last 10 s
    Unstable,
    /// below the silence level for 10 s or more
    Silence,
    NoData,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideInfo {
    pub name: String,
    pub mime: String,
    pub bytes: usize,
    /// unix seconds
    pub at: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSubchannel {
    pub id: u8,
    pub start: u16,
    pub size: u16,
    pub bitrate: u16,
    pub protection: String,
    pub audio: bool,
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveService {
    pub sid: u32,
    pub label: String,
    pub short_label: String,
    pub pty: Option<u8>,
    /// "DAB+", "DAB" or "data"
    pub kind: String,
    pub subch: Option<u8>,
    pub bitrate: u16,
    pub protection: String,
    pub audio_format: Option<String>,
    pub state: ServiceState,
    pub dls: Option<String>,
    /// DL Plus tags: (name, text)
    pub dl_plus: Vec<(String, String)>,
    pub item_running: bool,
    pub item_toggle: bool,
    pub dls_at: Option<u64>,
    pub slide: Option<SlideInfo>,
    pub slides: u64,
    pub data_objects: u64,
    /// one-second RMS and peak, dBFS
    pub level_db: Option<f32>,
    pub peak_db: Option<f32>,
    pub silent_s: u32,
    pub audio_at: Option<u64>,
    pub au_ok: u64,
    pub au_errors: u64,
    pub rs_uncorrectable: u64,
    pub superframes: u64,
    pub stats_at: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveMux {
    pub id: String,
    pub edi: String,
    pub connected: bool,
    pub connected_since: Option<u64>,
    pub last_error: Option<String>,
    pub bytes: u64,
    pub frames: u64,
    /// frames the decoder could not take in time
    pub dropped_frames: u64,
    /// times the receiver hung (took no frame) and was started anew
    pub receiver_restarts: u64,
    pub last_frame: Option<u64>,
    pub synced: bool,
    pub fib_error_rate: f32,
    pub eid: Option<u16>,
    pub ecc: Option<u8>,
    pub label: String,
    pub short_label: String,
    pub used_cu: u32,
    pub subchannels: Vec<LiveSubchannel>,
    pub services: Vec<LiveService>,
}

impl LiveMux {
    pub fn service_mut(&mut self, sid: u32) -> Option<&mut LiveService> {
        self.services.iter_mut().find(|s| s.sid == sid)
    }
}
