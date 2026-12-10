//! Taking in what an existing ODR setup has: the mux.conf of ODR-DabMux (with the compose file of
//! its encoders) as a mux and its stations, and the SI.xml of the programme guide another generator
//! made (ODR-SPI-Generator, hybridspi): the descriptions, logos and streams of the stations it names.
//! Both go into a config being edited; nothing is saved here.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use dabforge_config::Config;

/// The mux of an ODR-DabMux config (and its encoders) added to `into`. Notes say what was not
/// taken.
pub fn mux_conf(into: Config, mux_text: &str, compose: Option<&str>, mux_id: &str, media: &Path) -> Result<(Config, Vec<String>), String> {
    let mut imported = dabforge_odr::import(mux_text, compose, mux_id)?;
    let mut base = into.lowered();
    dabforge_odr::merge(&mut base, imported.config, &mut imported.notes)?;
    let mut config = base.upgraded();
    dabforge_odr::take_in_files(&mut config, media, &mut imported.notes);
    Ok((config, imported.notes))
}

/// The bytes a picture of the document names: a web address, or a file next to the document
/// (`base`: the folder it lies in, or the address it came from).
fn fetch(url: &str, base: Option<&str>) -> Option<Vec<u8>> {
    let get = |u: &str| -> Option<Vec<u8>> {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
        let mut b = Vec::new();
        agent.get(u).call().ok()?.into_reader().take(8 << 20).read_to_end(&mut b).ok()?;
        Some(b)
    };
    if url.starts_with("http://") || url.starts_with("https://") {
        return get(url);
    }
    let path = url.trim_start_matches("file://");
    if Path::new(path).is_absolute() {
        if let Ok(b) = std::fs::read(path) {
            return Some(b);
        }
    }
    match base {
        Some(b) if b.starts_with("http") => {
            let dir = b.rsplit_once('/').map(|(d, _)| d).unwrap_or(b);
            get(&format!("{dir}/{}", path.trim_start_matches('/')))
        }
        Some(b) => std::fs::read(Path::new(b).join(path.trim_start_matches('/'))).ok(),
        None => std::fs::read(path).ok(),
    }
}

/// Sizes a station keeps logos made for.
const SIZES: [&str; 5] = ["32x32", "112x32", "128x128", "320x240", "600x600"];

/// What an SI.xml says of the stations of `config` (by their SId): their description, their
/// streams and their logos (saved as PNG in `media`), where the config has none yet.
pub fn si_xml(mut config: Config, xml: &str, base: Option<&str>, media: &Path) -> (Config, Vec<String>) {
    let mut notes = Vec::new();
    let services = dabforge_content::radiodns::parse_si(xml);
    if services.is_empty() {
        notes.push("the document names no DAB service (no <service> with a dab: bearer)".into());
    }
    for s in services {
        let name = s.medium_name.clone().or(s.short_name.clone()).or(s.long_name.clone()).unwrap_or_else(|| format!("{:04X}", s.sid));
        let Some(st) = config.stations.iter_mut().find(|st| st.sid.is_some_and(|h| h.0 == s.sid)) else {
            notes.push(format!("{name} (SId {:04X}) is no station of this config: not taken", s.sid));
            continue;
        };
        let mut took = Vec::new();
        if let Some(d) = s.description.clone().filter(|d| !d.trim().is_empty() && st.description.as_deref().is_none_or(|x| x.trim().is_empty())) {
            st.description = Some(d.chars().take(180).collect());
            took.push("the description".to_string());
        }
        if st.streams.is_empty() && !s.streams.is_empty() {
            st.streams = s.streams.clone();
            took.push(format!("{} stream(s)", s.streams.len()));
        }
        let dir = media.join(&st.id);
        let mut best: Option<(u32, String)> = None;
        let mut logos = 0;
        for (url, w, h) in &s.logos {
            let Some(img) = fetch(url, base).and_then(|b| image::load_from_memory(&b).ok()) else {
                notes.push(format!("{name}: the logo {url} could not be read"));
                continue;
            };
            let key = format!("{}x{}", img.width(), img.height());
            let path = dir.join(format!("si-{key}.png"));
            let saved = std::fs::create_dir_all(&dir).and_then(|_| img.save_with_format(&path, image::ImageFormat::Png).map_err(std::io::Error::other));
            if let Err(e) = saved {
                notes.push(format!("{name}: the logo {url} was not saved ({e})"));
                continue;
            }
            let path = path.display().to_string();
            logos += 1;
            if SIZES.contains(&key.as_str()) && (img.width(), img.height()) == (*w, *h) {
                st.logo_sizes.entry(key).or_insert_with(|| path.clone());
            }
            // the largest square one is the logo the station's own sizes are made from
            if img.width() == img.height() && best.as_ref().is_none_or(|b| img.width() > b.0) {
                best = Some((img.width(), path));
            }
        }
        if let (Some((_, p)), None) = (best, &st.logo) {
            st.logo = Some(p);
        }
        if logos > 0 {
            took.push(format!("{logos} logo(s)"));
        }
        notes.push(if took.is_empty() { format!("{name}: nothing new (the config has it already)") } else { format!("{name}: took {}", took.join(", ")) });
    }
    (config, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_si_document_fills_in_its_stations() {
        let dir = std::env::temp_dir().join(format!("dabforge-si-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("logos")).unwrap();
        image::RgbImage::from_pixel(32, 32, image::Rgb([200, 0, 0])).save(dir.join("logos/a.png")).unwrap();
        image::RgbImage::from_pixel(600, 600, image::Rgb([200, 0, 0])).save(dir.join("logos/b.png")).unwrap();
        let xml = r#"<serviceInformation><services><service><mediumName>Radio One</mediumName>
            <mediaDescription><shortDescription>Hits</shortDescription></mediaDescription>
            <mediaDescription><multimedia url="logos/a.png" type="logo_colour_square"/></mediaDescription>
            <mediaDescription><multimedia url="logos/b.png" width="600" height="600"/></mediaDescription>
            <bearer id="dab:ce1.c181.c221.0"/></service>
            <service><mediumName>Other</mediumName><bearer id="dab:ce1.c181.c999.0"/></service></services></serviceInformation>"#;
        let mut cfg = Config::default();
        cfg.stations.push(dabforge_config::Station { id: "one".into(), label: "Radio One".into(), short_label: "One".into(), sid: Some(dabforge_config::Hex(0xC221)), ..Default::default() });
        let (cfg, notes) = si_xml(cfg, xml, Some(dir.to_str().unwrap()), &dir.join("media"));
        let st = &cfg.stations[0];
        assert_eq!(st.description.as_deref(), Some("Hits"));
        assert_eq!(st.logo_sizes.keys().collect::<Vec<_>>(), ["32x32", "600x600"]);
        assert!(st.logo.as_deref().is_some_and(|l| l.ends_with("si-600x600.png")));
        assert!(notes.iter().any(|n| n.contains("C999")), "{notes:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
