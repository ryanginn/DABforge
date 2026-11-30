//! DABforge configuration: the data model of the config file (TOML), capacity units of
//! sub-channels and validation of a whole config.

pub mod band;
pub mod cu;
mod hex;
mod model;
pub mod partner;
mod protection;
mod stations;
pub mod validate;
pub mod vars;

pub use stations::{output_id, packet_len_for};

pub use hex::Hex;
pub use model::*;
pub use protection::{Profile, Protection};

impl Config {
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        let mut c: Self = toml::from_str(text)?;
        let stations = c.stations.iter_mut().filter_map(|s| s.sls.as_mut());
        let outputs = c.sources.iter_mut().flat_map(|s| s.outputs.iter_mut()).filter_map(|o| o.sls.as_mut());
        let services = c.muxes.iter_mut().flat_map(|m| m.services.iter_mut()).filter_map(|s| s.sls.as_mut());
        stations.chain(outputs).chain(services).for_each(Sls::adopt_legacy);
        // ARTIST_JOIN among the kept settings (several artists of a title joined for the slides): a
        // clean-up of the titles here
        let join = |dls: &mut Option<Dls>, sls: &mut Option<Sls>| {
            if let (Some(d), Some(s)) = (dls.as_mut(), sls.as_mut()) {
                if s.legacy.remove("ARTIST_JOIN").is_some() && !d.filters.iter().any(|f| f == "join_artists") {
                    d.filters.push("join_artists".into());
                }
            }
        };
        c.stations.iter_mut().for_each(|s| join(&mut s.dls, &mut s.sls));
        c.sources.iter_mut().flat_map(|s| s.outputs.iter_mut()).for_each(|o| join(&mut o.dls, &mut o.sls));
        c.muxes.iter_mut().flat_map(|m| m.services.iter_mut()).for_each(|s| join(&mut s.dls, &mut s.sls));
        Ok(c)
    }

    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }
}

/// A text with the logins inside its addresses left out: "http://user:pass@host/x" becomes
/// "http://***@host/x". For what is shown to those who may look but not change, and for messages
/// that name an address. An address of datagrams keeps what stands before its @: there it is the
/// interface, not a login.
pub fn hide_logins(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let scheme = head[..i].rsplit(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
        // the host of the address ends at the first of these
        let end = tail.find(|c: char| matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>') || c.is_whitespace()).unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) if !scheme.eq_ignore_ascii_case("udp") => {
                out.push_str("***");
                rest = &tail[at..];
            }
            _ => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// The texts of a texts file (`dls.texts_file`): one per line; empty lines, lines of "#####" and
/// lines with "=" (settings of the program that wrote the file) are left out.
pub fn texts_of_file(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("#####") && !l.contains('=')).map(str::to_string).collect()
}

/// Port number of a listen address or URI: "0.0.0.0:9090", "tcp://*:9001", "[::]:80".
pub fn port_of(addr: &str) -> Option<u16> {
    let tail = addr.rsplit(':').next()?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() != tail.trim_end_matches('/').len() {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(port_of("0.0.0.0:9090"), Some(9090));
        assert_eq!(port_of("tcp://*:9001"), Some(9001));
        assert_eq!(port_of("tcp://odr-dabmux:9003"), Some(9003));
        assert_eq!(port_of("[::]:80"), Some(80));
        assert_eq!(port_of("/data/spi.dat"), None);
        assert_eq!(port_of("http://host:8000/stream"), None);
    }

    #[test]
    fn logins_inside_addresses_are_left_out() {
        assert_eq!(hide_logins("http://user:secret@stream.example:8000/one"), "http://***@stream.example:8000/one");
        assert_eq!(hide_logins("https://token@host.example"), "https://***@host.example");
        assert_eq!(hide_logins("http://stream.example/one?mail=a@b.example"), "http://stream.example/one?mail=a@b.example");
        assert_eq!(hide_logins("no answer from http://u:p@a.example/x (timed out), then http://b.example/y"), "no answer from http://***@a.example/x (timed out), then http://b.example/y");
        assert_eq!(hide_logins("udp://192.168.1.2@239.1.2.3:9000"), "udp://192.168.1.2@239.1.2.3:9000");
        assert_eq!(hide_logins("http://u:p@ss@host.example/"), "http://***@host.example/");
        assert_eq!(hide_logins("plain text, 3 @ 4"), "plain text, 3 @ 4");
    }
}
