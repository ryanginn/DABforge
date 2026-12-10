//! Import of an existing ODR setup: an ODR-DabMux config file and, optionally, the docker-compose
//! file that runs odr-audioenc / odr-padenc and the slideshow helpers next to it, or the
//! Supervisor programs that run them.

pub mod compose;
pub mod export;
#[cfg(feature = "house")]
// the file is kept outside the repository: the formatter must not look for it
#[rustfmt::skip]
mod house;
pub mod info;
pub mod muxconf;
pub mod supervisor;

use dabforge_config::{Config, Input};

pub struct Import {
    pub config: Config,
    /// Everything that was not imported or needs a look.
    pub notes: Vec<String>,
}

pub fn import(mux_conf: &str, compose: Option<&str>, mux_id: &str) -> Result<Import, String> {
    let mut notes = Vec::new();
    let mux = muxconf::import_mux(mux_conf, mux_id, &mut notes)?;
    let mut config = Config { muxes: vec![mux], ..Default::default() };
    // the encoders: a docker-compose file, or the programs of Supervisor
    if let Some(text) = compose {
        if supervisor::looks_like(text) {
            supervisor::import_supervisor(text, &mut config, &mut notes)?;
        } else {
            compose::import_compose(text, &mut config, &mut notes)?;
        }
    }
    Ok(Import { config, notes })
}

/// Adds an imported mux and its sources to an existing config. Source ids already taken get the mux id
/// as a prefix; the sub-channels are updated to match.
/// Files named relative to the compose file (logos, the file of texts) as paths from `dir`, the
/// directory of that file: the config may be kept and run somewhere else.
pub fn rebase_files(config: &mut Config, dir: &std::path::Path) {
    let rebase = |p: &mut Option<String>| {
        if let Some(rel) = p.as_deref().filter(|v| !v.is_empty() && !v.starts_with('/')) {
            *p = Some(dir.join(rel.trim_start_matches("./")).to_string_lossy().into_owned());
        }
    };
    let both = |dls: Option<&mut dabforge_config::Dls>, sls: Option<&mut dabforge_config::Sls>| {
        if let Some(d) = dls {
            rebase(&mut d.texts_file);
        }
        if let Some(s) = sls {
            rebase(&mut s.logo);
            rebase(&mut s.logo_wide);
            rebase(&mut s.wordmark);
        }
    };
    for st in &mut config.stations {
        both(st.dls.as_mut(), st.sls.as_mut());
    }
    for o in config.sources.iter_mut().flat_map(|s| s.outputs.iter_mut()) {
        both(o.dls.as_mut(), o.sls.as_mut());
    }
    // a file delay_ms (milliseconds) in the directory of the logos and slides: the delay as it
    // was last set while the encoder ran, which wins over what the compose file says
    let tuned = |files: [Option<&String>; 3]| -> Option<u32> {
        let dir = files.into_iter().flatten().find_map(|f| std::path::Path::new(f).parent().map(|d| d.to_path_buf()))?;
        let dir = if dir.ends_with("sls") { dir.parent()?.to_path_buf() } else { dir };
        std::fs::read_to_string(dir.join("delay_ms")).ok()?.trim().parse::<f64>().ok().map(|v| v.max(0.0) as u32)
    };
    for src in &mut config.sources {
        let found = src
            .outputs
            .iter()
            .find_map(|o| tuned([o.sls.as_ref().and_then(|s| s.logo.as_ref()), o.sls.as_ref().and_then(|s| s.logo_wide.as_ref()), o.dls.as_ref().and_then(|d| d.texts_file.as_ref())]));
        if let Some(ms) = found.filter(|_| src.retime) {
            src.delay_ms = Some(ms);
        }
    }
}

/// Makes an imported config independent of the setup it came from, so that setup can be switched
/// off and removed: the logos, wide logos and wordmarks it names are copied into `media` (the
/// folder of files of the config, as the web UI keeps them), and the lines of a texts file become
/// texts of the config. What could not be read is named in `notes` and left as it was.
pub fn take_in_files(config: &mut Config, media: &std::path::Path, notes: &mut Vec<String>) {
    use dabforge_config::{Dls, Sls};
    let mut take = |owner: &str, dls: Option<&mut Dls>, sls: Option<&mut Sls>| {
        if let Some(d) = dls {
            if let Some(file) = d.texts_file.clone() {
                match std::fs::read_to_string(&file) {
                    Ok(text) => {
                        for t in dabforge_config::texts_of_file(&text) {
                            if !d.texts.contains(&t) {
                                d.texts.push(t);
                            }
                        }
                        d.texts_file = None;
                    }
                    Err(e) => notes.push(format!("{owner}: the texts file {file} is not read ({e}), it stays named")),
                }
            }
        }
        let Some(s) = sls else { return };
        for (slot, path) in [("logo", &mut s.logo), ("logo-wide", &mut s.logo_wide), ("wordmark", &mut s.wordmark)] {
            let Some(from) = path.clone().filter(|p| !p.is_empty() && !std::path::Path::new(p).starts_with(media)) else { continue };
            let ext = std::path::Path::new(&from).extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
            let to = media.join(owner).join(format!("{slot}.{ext}"));
            match std::fs::create_dir_all(media.join(owner)).and_then(|_| std::fs::copy(&from, &to)) {
                Ok(_) => *path = Some(to.to_string_lossy().into_owned()),
                Err(e) => notes.push(format!("{owner}: {from} is not copied ({e}), it stays named")),
            }
        }
    };
    for st in &mut config.stations {
        take(&st.id, st.dls.as_mut(), st.sls.as_mut());
    }
    for src in &mut config.sources {
        for o in &mut src.outputs {
            take(&format!("{}-{}", src.id, o.id), o.dls.as_mut(), o.sls.as_mut());
        }
    }
    for m in &mut config.muxes {
        for s in &mut m.services {
            let name = s.station.clone().or_else(|| s.take.clone()).unwrap_or_else(|| s.id.clone());
            take(&format!("{}-{name}", m.id), s.dls.as_mut(), s.sls.as_mut());
        }
    }
}

pub fn merge(into: &mut Config, imported: Config, notes: &mut Vec<String>) -> Result<(), String> {
    for m in &imported.muxes {
        if into.muxes.iter().any(|x| x.id == m.id) {
            return Err(format!("the config already has a mux '{}'", m.id));
        }
    }
    let prefix = imported.muxes.first().map(|m| m.id.clone()).unwrap_or_default();
    let mut muxes = imported.muxes;
    for mut src in imported.sources {
        if into.sources.iter().any(|x| x.id == src.id) {
            let new_id = format!("{prefix}-{}", src.id);
            notes.push(format!("source '{}' renamed to '{new_id}' (the id was taken)", src.id));
            for m in &mut muxes {
                for s in &mut m.subchannels {
                    if let Input::Encoder { output, .. } = &mut s.input {
                        if let Some(rest) = output.strip_prefix(&format!("{}/", src.id)) {
                            *output = format!("{new_id}/{rest}");
                        }
                    }
                }
            }
            src.id = new_id;
        }
        into.sources.push(src);
    }
    into.muxes.extend(muxes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_import_takes_the_files_of_the_old_setup_in() {
        let dir = std::env::temp_dir().join(format!("dabforge-take-in-{}", std::process::id()));
        let old = dir.join("old");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("logo.png"), b"png bytes").unwrap();
        std::fs::write(old.join("texts.src"), "Test broadcast on channel 5A\n#####\nSETTING=1\n\nText the studio\n").unwrap();
        let mut cfg = Config::from_toml(&format!(
            "[[station]]\nid = \"one\"\nlabel = \"Radio One\"\nshort_label = \"One\"\n[station.dls]\ntexts = [\"Text the studio\"]\ntexts_file = \"{}\"\n[station.sls]\nlogo = \"{}\"\nlogo_wide = \"{}\"\n",
            old.join("texts.src").display(),
            old.join("logo.png").display(),
            old.join("gone.png").display()
        ))
        .unwrap();
        let media = dir.join("dabforge.media");
        let mut notes = Vec::new();
        take_in_files(&mut cfg, &media, &mut notes);
        let st = &cfg.stations[0];
        let dls = st.dls.as_ref().unwrap();
        assert_eq!(dls.texts, ["Text the studio", "Test broadcast on channel 5A"], "the lines of the file, without what was there already");
        assert_eq!(dls.texts_file, None);
        let logo = media.join("one").join("logo.png");
        assert_eq!(st.sls.as_ref().unwrap().logo.as_deref(), Some(logo.to_str().unwrap()));
        assert_eq!(std::fs::read(&logo).unwrap(), b"png bytes");
        // a file that is not there stays named, and the note says so
        assert!(st.sls.as_ref().unwrap().logo_wide.as_deref().unwrap().ends_with("gone.png"));
        assert_eq!(notes.len(), 1, "{notes:?}");
        // taken in already: a second run changes nothing
        let before = cfg.clone();
        take_in_files(&mut cfg, &media, &mut Vec::new());
        assert_eq!(cfg.stations[0].sls, before.stations[0].sls);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_renames_taken_sources() {
        let compose = "services:\n  enc-one:\n    environment:\n    - AUDIOENC_OUTPUT=tcp://mux:9001\n    - AUDIOENC_BITRATE=104\n";
        let a = import(muxconf::SAMPLE, Some(compose), "a").unwrap();
        let b = import(muxconf::SAMPLE, Some(compose), "b").unwrap();
        let mut cfg = a.config;
        let mut notes = Vec::new();
        merge(&mut cfg, b.config, &mut notes).unwrap();
        assert_eq!(cfg.sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["one", "b-one"]);
        assert_eq!(cfg.muxes[1].subchannels[0].input, Input::Encoder { output: "b-one/main".into(), external_zmq: Some("tcp://*:9001".into()) });
    }
}
