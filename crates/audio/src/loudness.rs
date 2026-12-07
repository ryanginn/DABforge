//! Slow loudness normalisation of one programme: a single gain, set from its loudness over the last
//! minutes and moved by a fraction of a dB a minute. Nothing else is done to the sound (no
//! compression, no limiter): a station keeps its own sound and only its level changes, too slowly
//! to be heard as a change.
//!
//! The loudness is that of the sound before the gain (so the gain does not chase itself): the
//! EBU R128 short-term loudness, taken once a second, over a window of minutes, gated as R128 gates
//! the integrated loudness (absolute gate at -70 LUFS, then 10 LU below the mean), so pauses and
//! silence do not count. A boost is only taken as far as the true peak of the window leaves room
//! below -1 dBTP; a cut is always taken.

use std::collections::VecDeque;

/// Seconds of gated loudness the window must hold before the gain moves.
const LEARN_S: usize = 30;
/// The highest true peak a boost may lead to (dBTP).
const PEAK_CEILING_DB: f32 = -1.0;
/// After a change of stream (a backup took over, the main stream came back, a reconnection) the
/// gain may move this much faster for a while, to meet the level of the new stream sooner.
const FAST_RATE_DB_PER_MIN: f32 = 2.0;
const FAST_S: u32 = 120;
/// Closer than this to where the gain wants to be counts as being there (dB).
const NEAR_DB: f32 = 0.25;

/// What the normalisation is told to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub on: bool,
    pub target_lufs: f32,
    /// the gain stays within +- this (dB)
    pub max_db: f32,
    /// the most the gain moves in a minute (dB)
    pub rate_db_per_min: f32,
    /// the length of the window the loudness is taken over (seconds)
    pub window_s: u32,
    /// the station's own fixed volume, put on after this gain: the target is the loudness on air,
    /// with it
    pub fixed_db: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { on: false, target_lufs: -14.0, max_db: 6.0, rate_db_per_min: 0.5, window_s: 300, fixed_db: 0.0 }
    }
}

/// Where the normalisation stands, for the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    /// switched off (a gain left from before goes back to 0 dB)
    #[default]
    Off,
    /// not enough sound measured yet
    Learning,
    /// on its way to the target
    Moving,
    /// at the target
    AtTarget,
    /// at the end of the range it may use
    AtLimit,
    /// wants a boost the peaks leave no room for
    NoHeadroom,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Off => "off",
            State::Learning => "learning",
            State::Moving => "moving",
            State::AtTarget => "at_target",
            State::AtLimit => "at_limit",
            State::NoHeadroom => "no_headroom",
        }
    }
}

pub struct AutoLevel {
    settings: Settings,
    /// one short-term loudness (LUFS, None in silence) and one true peak (dBTP) per second
    seconds: VecDeque<(Option<f32>, Option<f32>)>,
    /// the gain now (dB)
    pub gain_db: f32,
    /// the loudness on air over the window (gated; with this gain and the fixed volume), once
    /// there is enough of it
    pub window_lufs: Option<f32>,
    pub state: State,
    fast_s: u32,
}

impl Default for AutoLevel {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoLevel {
    pub fn new() -> Self {
        Self { settings: Settings::default(), seconds: VecDeque::new(), gain_db: 0.0, window_lufs: None, state: State::Off, fast_s: 0 }
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// New settings; the gain moves on from where it is.
    pub fn set(&mut self, s: Settings) {
        let s = Settings { max_db: s.max_db.clamp(0.0, 20.0), rate_db_per_min: s.rate_db_per_min.clamp(0.01, 10.0), window_s: s.window_s.clamp(LEARN_S as u32, 3600), ..s };
        self.settings = s;
        while self.seconds.len() > s.window_s as usize {
            self.seconds.pop_front();
        }
    }

    /// Another stream plays from now on: what was measured belongs to the one before.
    pub fn new_stream(&mut self) {
        self.seconds.clear();
        self.window_lufs = None;
        self.fast_s = FAST_S;
    }

    /// The gain as a factor.
    pub fn gain(&self) -> f32 {
        10f32.powf(self.gain_db / 20.0)
    }

    /// The loudness of the window, gated as R128 gates the integrated loudness; None while fewer
    /// than `LEARN_S` seconds pass the gates.
    fn gated(&self) -> Option<f32> {
        let energy = |l: f32| 10f64.powf(f64::from(l) / 10.0);
        let loud: Vec<f64> = self.seconds.iter().filter_map(|(l, _)| *l).filter(|&l| l > -70.0).map(energy).collect();
        if loud.len() < LEARN_S {
            return None;
        }
        let mean = loud.iter().sum::<f64>() / loud.len() as f64;
        let gate = mean / 10.0; // 10 LU below
        let kept: Vec<f64> = loud.into_iter().filter(|&e| e >= gate).collect();
        if kept.len() < LEARN_S {
            return None;
        }
        Some((10.0 * (kept.iter().sum::<f64>() / kept.len() as f64).log10()) as f32)
    }

    /// One second of sound went by: its short-term loudness and its true peak, both of the sound
    /// before the gain. The gain moves by at most a second's share of the rate.
    pub fn second(&mut self, short_term_lufs: Option<f32>, true_peak_db: Option<f32>) {
        let s = self.settings;
        self.seconds.push_back((short_term_lufs.filter(|l| l.is_finite()), true_peak_db.filter(|p| p.is_finite())));
        while self.seconds.len() > s.window_s as usize {
            self.seconds.pop_front();
        }
        // as it goes on air without this gain: with the station's fixed volume
        let heard = self.gated().map(|l| l + s.fixed_db);
        let rate = if self.fast_s > 0 { s.rate_db_per_min.max(FAST_RATE_DB_PER_MIN) } else { s.rate_db_per_min };
        self.fast_s = self.fast_s.saturating_sub(1);
        let (want, state) = if !s.on {
            (0.0, State::Off)
        } else if let Some(l) = heard {
            let mut want = (s.target_lufs - l).clamp(-s.max_db, s.max_db);
            let mut state = if (s.target_lufs - l).abs() > s.max_db { State::AtLimit } else { State::AtTarget };
            if want > 0.0 {
                let peak = self.seconds.iter().filter_map(|(_, p)| *p).fold(f32::NEG_INFINITY, f32::max) + s.fixed_db;
                let room = if peak.is_finite() { (PEAK_CEILING_DB - peak).max(0.0) } else { 0.0 };
                if want > room {
                    want = room;
                    state = State::NoHeadroom;
                }
            }
            (want, state)
        } else {
            // nothing to go by yet: the gain stays where it is
            (self.gain_db, State::Learning)
        };
        let step = rate / 60.0;
        let diff = want - self.gain_db;
        self.gain_db += diff.clamp(-step, step);
        self.window_lufs = heard.map(|l| l + self.gain_db);
        self.state = match state {
            State::AtTarget | State::AtLimit | State::NoHeadroom if (want - self.gain_db).abs() > NEAR_DB => State::Moving,
            other => other,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(target: f32) -> Settings {
        Settings { on: true, target_lufs: target, ..Settings::default() }
    }

    /// `n` seconds of a steady programme.
    fn run(a: &mut AutoLevel, n: usize, lufs: f32, peak: f32) {
        for _ in 0..n {
            a.second(Some(lufs), Some(peak));
        }
    }

    #[test]
    fn a_quiet_station_comes_up_slowly_and_stops_at_the_limit() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 29, -20.0, -12.0);
        assert_eq!(a.gain_db, 0.0, "nothing moves before {LEARN_S} s of sound");
        assert_eq!(a.state, State::Learning);
        run(&mut a, 60, -20.0, -12.0);
        assert!((a.gain_db - 0.5).abs() < 1e-3, "0.5 dB in a minute, not {}", a.gain_db);
        assert_eq!(a.state, State::Moving);
        run(&mut a, 3600, -20.0, -12.0);
        assert!((a.gain_db - 6.0).abs() < 1e-3, "it stops at the 6 dB it wants, {}", a.gain_db);
        assert_eq!(a.state, State::AtTarget);
    }

    #[test]
    fn a_loud_station_goes_down_and_a_cut_never_waits_for_room() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 3600, -8.0, 1.5);
        assert!((a.gain_db + 6.0).abs() < 1e-3, "{}", a.gain_db);
        let mut b = AutoLevel::new();
        b.set(on(-14.0));
        run(&mut b, 3600, -10.0, 1.5);
        assert!((b.gain_db + 4.0).abs() < 1e-3, "{}", b.gain_db);
        assert_eq!(b.state, State::AtTarget);
    }

    #[test]
    fn far_off_it_shows_the_limit() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 3600, -2.0, -1.5);
        assert!((a.gain_db + 6.0).abs() < 1e-3);
        assert_eq!(a.state, State::AtLimit);
    }

    #[test]
    fn a_boost_stops_where_the_peaks_would_pass_minus_one_dbtp() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        // 6 dB too quiet, but peaks at -3.5 dBTP: room for 2.5 dB only
        run(&mut a, 3600, -20.0, -3.5);
        assert!((a.gain_db - 2.5).abs() < 1e-3, "{}", a.gain_db);
        assert_eq!(a.state, State::NoHeadroom);
    }

    #[test]
    fn the_target_is_the_loudness_on_air_with_the_fixed_volume() {
        // -10 LUFS at the input, -4 dB of fixed volume: -14 on air, already the target
        let mut a = AutoLevel::new();
        a.set(Settings { fixed_db: -4.0, ..on(-14.0) });
        run(&mut a, 3600, -10.0, -6.0);
        assert!(a.gain_db.abs() < 1e-3, "{}", a.gain_db);
        assert!(a.window_lufs.is_some_and(|l| (l + 14.0).abs() < 0.01), "{:?}", a.window_lufs);
        // a target of -13 on air: 1 dB up, the peaks then -9 dBTP on air
        let mut b = AutoLevel::new();
        b.set(Settings { fixed_db: -4.0, ..on(-13.0) });
        run(&mut b, 3600, -10.0, -6.0);
        assert!((b.gain_db - 1.0).abs() < 1e-3, "{}", b.gain_db);
        // peaks at +2.5 dBTP at the input are -1.5 on air: room for 0.5 dB
        let mut c = AutoLevel::new();
        c.set(Settings { fixed_db: -4.0, ..on(-13.0) });
        run(&mut c, 3600, -10.0, 2.5);
        assert!((c.gain_db - 0.5).abs() < 1e-3, "{}", c.gain_db);
        assert_eq!(c.state, State::NoHeadroom);
    }

    #[test]
    fn silence_and_pauses_do_not_move_it() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 600, -14.0, -3.0);
        assert!(a.gain_db.abs() < 1e-3);
        // a long pause: no loudness, nothing moves
        for _ in 0..600 {
            a.second(None, None);
        }
        assert!(a.gain_db.abs() < 1e-3);
        // quiet talk between songs is gated away (more than 10 LU below the music)
        let mut b = AutoLevel::new();
        b.set(on(-14.0));
        for i in 0..1200 {
            b.second(Some(if i % 60 < 50 { -14.0 } else { -40.0 }), Some(-3.0));
        }
        assert!(b.gain_db.abs() < 0.05, "{}", b.gain_db);
    }

    #[test]
    fn switched_off_it_goes_back_to_zero_slowly() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 3600, -10.0, 1.0);
        assert!((a.gain_db + 4.0).abs() < 1e-3);
        a.set(Settings { on: false, ..on(-14.0) });
        run(&mut a, 60, -10.0, 1.0);
        assert!((a.gain_db + 3.5).abs() < 1e-3, "0.5 dB back in a minute, {}", a.gain_db);
        run(&mut a, 3600, -10.0, 1.0);
        assert!(a.gain_db.abs() < 1e-3);
        assert_eq!(a.state, State::Off);
    }

    #[test]
    fn a_new_stream_is_learnt_anew_and_met_faster() {
        let mut a = AutoLevel::new();
        a.set(on(-14.0));
        run(&mut a, 3600, -10.0, 1.0);
        assert!((a.gain_db + 4.0).abs() < 1e-3);
        a.new_stream();
        run(&mut a, 29, -18.0, -6.0);
        assert!((a.gain_db + 4.0).abs() < 1e-3, "it holds while it learns the new stream");
        assert_eq!(a.state, State::Learning);
        let before = a.gain_db;
        run(&mut a, 60, -18.0, -6.0);
        // most of the minute at 2 dB a minute
        assert!(a.gain_db - before > 1.5, "{}", a.gain_db - before);
    }
}
