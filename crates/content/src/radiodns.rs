//! What a station publishes about itself, found through RadioDNS (ETSI TS 103 270): the name of the
//! DAB service under radiodns.org leads (CNAME) to a name of the broadcaster, whose
//! `_radioepg._tcp` SRV record names the server that has `/radiodns/spi/3.1/SI.xml`. Out of that
//! document come the names, the description and the logos of the service.

use std::collections::HashMap;
use std::io::Read;
use std::net::UdpSocket;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use dabforge_config::{SpiDoc, SpiService};

/// What was found for one service.
#[derive(Clone, Default)]
pub struct Published {
    /// the server it came from
    pub from: String,
    pub short_name: Option<String>,
    pub medium_name: Option<String>,
    pub description: Option<String>,
    /// logos by (width, height), as PNG
    pub logos: HashMap<(u32, u32), Vec<u8>>,
}

const TYPE_CNAME: u16 = 5;
const TYPE_SRV: u16 = 33;

/// The first name server of the system.
fn resolver() -> Option<String> {
    let text = std::fs::read_to_string("/etc/resolv.conf").ok()?;
    text.lines().filter_map(|l| l.trim().strip_prefix("nameserver")).map(|a| a.trim().to_string()).find(|a| !a.is_empty())
}

/// A name out of a DNS message at `pos` (following pointers); the position after it in the record.
fn read_name(msg: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut hops = 0;
    loop {
        let len = *msg.get(pos)? as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            let to = ((len & 0x3F) << 8) | *msg.get(pos + 1)? as usize;
            end.get_or_insert(pos + 2);
            pos = to;
            hops += 1;
            if hops > 16 {
                return None;
            }
            continue;
        }
        labels.push(String::from_utf8_lossy(msg.get(pos + 1..pos + 1 + len)?).to_string());
        pos += 1 + len;
    }
    Some((labels.join("."), end.unwrap_or(pos)))
}

/// One question to the system's name server; the records of the asked type as (name or target, port).
fn query(name: &str, qtype: u16) -> Vec<(String, u16)> {
    let Some(server) = resolver() else { return Vec::new() };
    let mut q = vec![0x4a, 0x7b, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Vec::new();
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]);
    let Ok(sock) = UdpSocket::bind(if server.contains(':') { "[::]:0" } else { "0.0.0.0:0" }) else { return Vec::new() };
    let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
    if sock.send_to(&q, (server.as_str(), 53)).is_err() {
        return Vec::new();
    }
    let mut buf = [0u8; 2048];
    let Ok((n, _)) = sock.recv_from(&mut buf) else { return Vec::new() };
    let msg = &buf[..n];
    if n < 12 || msg[..2] != q[..2] {
        return Vec::new();
    }
    let (questions, answers) = (u16::from_be_bytes([msg[4], msg[5]]), u16::from_be_bytes([msg[6], msg[7]]));
    let mut pos = 12;
    for _ in 0..questions {
        let Some((_, p)) = read_name(msg, pos) else { return Vec::new() };
        pos = p + 4;
    }
    let mut out = Vec::new();
    for _ in 0..answers {
        let Some((_, p)) = read_name(msg, pos) else { break };
        let Some(head) = msg.get(p..p + 10) else { break };
        let rtype = u16::from_be_bytes([head[0], head[1]]);
        let rdlen = u16::from_be_bytes([head[8], head[9]]) as usize;
        let rdata = p + 10;
        if rtype == qtype {
            match qtype {
                TYPE_CNAME => {
                    if let Some((target, _)) = read_name(msg, rdata) {
                        out.push((target, 0));
                    }
                }
                TYPE_SRV => {
                    if let (Some(port), Some((target, _))) = (msg.get(rdata + 4..rdata + 6), read_name(msg, rdata + 6)) {
                        out.push((target, u16::from_be_bytes([port[0], port[1]])));
                    }
                }
                _ => {}
            }
        }
        pos = rdata + rdlen;
    }
    out
}

/// The value of an attribute in the text of a tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(i) = tag.find(&format!("{name}={quote}")) {
            let rest = &tag[i + name.len() + 2..];
            return rest.find(quote).map(|e| unescape(&rest[..e]));
        }
    }
    None
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The text of the first element of that name in a piece of XML.
fn element_text(xml: &str, name: &str) -> Option<String> {
    let open = xml.find(&format!("<{name}"))?;
    let after = open + xml[open..].find('>')? + 1;
    let close = after + xml[after..].find(&format!("</{name}>"))?;
    let text = xml[after..close].trim();
    let text = text.strip_prefix("<![CDATA[").and_then(|t| t.strip_suffix("]]>")).unwrap_or(text);
    Some(unescape(text.trim())).filter(|t| !t.is_empty())
}

/// The opening tags of that name in a piece of XML.
fn tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    let open = format!("<{name}");
    while let Some(i) = rest.find(&open) {
        let from = &rest[i..];
        let Some(end) = from.find('>') else { break };
        // not a longer name that starts the same
        if from[open.len()..].starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            out.push(&from[..=end]);
        }
        rest = &from[end + 1..];
    }
    out
}

/// A picture from the web as PNG of the size it says it has; None when it is something else.
fn fetch_logo(agent: &ureq::Agent, url: &str, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    agent.get(url).call().ok()?.into_reader().take(2 << 20).read_to_end(&mut bytes).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    if (img.width(), img.height()) != (w, h) {
        return None;
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

fn gcc(ecc: u8, sid: u32) -> String {
    let nibble = if sid > 0xFFFF { (sid >> 20) & 0xF } else { (sid >> 12) & 0xF };
    format!("{nibble:x}{ecc:02x}")
}

/// Looks one service up; None when it publishes nothing that could be found.
fn lookup_one(doc: &SpiDoc, s: &SpiService) -> Option<Published> {
    let g = gcc(s.ecc.unwrap_or(doc.ecc), s.sid);
    let sid = if s.sid > 0xFFFF { format!("{:08x}", s.sid) } else { format!("{:04x}", s.sid) };
    let bearer = format!("dab:{g}.{:04x}.{sid}.{}", doc.eid, s.scids);
    let fqdn = query(&format!("{}.{sid}.{:04x}.{g}.dab.radiodns.org", s.scids, doc.eid), TYPE_CNAME).into_iter().next()?.0;
    let (host, port) = query(&format!("_radioepg._tcp.{fqdn}"), TYPE_SRV).into_iter().next()?;
    let base = if port == 443 { format!("https://{host}") } else { format!("http://{host}:{port}") };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
    let mut xml = String::new();
    agent.get(&format!("{base}/radiodns/spi/3.1/SI.xml")).call().ok()?.into_reader().take(8 << 20).read_to_string(&mut xml).ok()?;
    // the service of the document that has this bearer
    let block = xml
        .split("<service")
        .skip(1)
        .map(|b| b.split("</service>").next().unwrap_or(b))
        .find(|b| tags(b, "bearer").iter().any(|t| attr(t, "id").is_some_and(|id| id.eq_ignore_ascii_case(&bearer))))?;
    let mut found = Published {
        from: host,
        short_name: element_text(block, "shortName"),
        medium_name: element_text(block, "mediumName"),
        description: element_text(block, "shortDescription"),
        logos: HashMap::new(),
    };
    for t in tags(block, "multimedia") {
        let Some(url) = attr(t, "url") else { continue };
        let size = match attr(t, "type").as_deref() {
            Some("logo_colour_square") => Some((32, 32)),
            Some("logo_colour_rectangle") => Some((112, 32)),
            _ => attr(t, "width").and_then(|w| w.parse().ok()).zip(attr(t, "height").and_then(|h| h.parse().ok())),
        };
        let Some((w, h)) = size.filter(|s| crate::spi::SIZES.iter().any(|k| (k.0, k.1) == *s)) else { continue };
        let url = if url.starts_with("http") { url } else { format!("{base}/radiodns/spi/3.1/{}", url.trim_start_matches('/')) };
        if let Some(png) = fetch_logo(&agent, &url, w, h) {
            found.logos.entry((w, h)).or_insert(png);
        }
    }
    Some(found)
}

type Cache = Mutex<HashMap<String, (Instant, Option<Published>)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// What the stations of a document publish themselves, by SId. Asked again after ten minutes; a
/// station that publishes nothing is simply not in the answer.
pub fn lookup(doc: &SpiDoc) -> HashMap<u32, Published> {
    let mut out = HashMap::new();
    for s in &doc.services {
        let key = format!("{:02x}.{:04x}.{:x}.{}", s.ecc.unwrap_or(doc.ecc), doc.eid, s.sid, s.scids);
        let cached = cache().lock().ok().and_then(|c| c.get(&key).filter(|(at, _)| at.elapsed() < Duration::from_secs(600)).map(|(_, p)| p.clone()));
        let found = match cached {
            Some(p) => p,
            None => {
                let p = lookup_one(doc, s);
                if let Ok(mut c) = cache().lock() {
                    c.insert(key, (Instant::now(), p.clone()));
                }
                p
            }
        };
        if let Some(p) = found {
            out.insert(s.sid, p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_gives_names_and_logos_of_a_service() {
        let xml = r#"<service><shortName xml:lang="en">One</shortName><mediumName>Radio One</mediumName>
            <mediaDescription><shortDescription><![CDATA[Music & more]]></shortDescription></mediaDescription>
            <mediaDescription><multimedia url="http://a.example/32.png" type="logo_colour_square"/></mediaDescription>
            <mediaDescription><multimedia url="http://a.example/320.png" type="logo_unrestricted" width="320" height="240"/></mediaDescription>
            <bearer id="dab:4e1.4abc.4001.0" cost="20"/></service>"#;
        assert_eq!(element_text(xml, "shortName").as_deref(), Some("One"));
        assert_eq!(element_text(xml, "mediumName").as_deref(), Some("Radio One"));
        assert_eq!(element_text(xml, "shortDescription").as_deref(), Some("Music & more"));
        let m = tags(xml, "multimedia");
        assert_eq!(m.len(), 2);
        assert_eq!(attr(m[1], "width").as_deref(), Some("320"));
        assert_eq!(attr(tags(xml, "bearer")[0], "id").as_deref(), Some("dab:4e1.4abc.4001.0"));
    }

    #[test]
    fn names_in_a_dns_answer_follow_pointers() {
        // "a.example" at 12, then a pointer to it at 23
        let mut msg = vec![0u8; 12];
        msg.extend_from_slice(&[1, b'a', 7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0]);
        msg.extend_from_slice(&[3, b'w', b'w', b'w', 0xC0, 12]);
        assert_eq!(read_name(&msg, 12), Some(("a.example".into(), 23)));
        assert_eq!(read_name(&msg, 23), Some(("www.a.example".into(), 29)));
    }
}

/// A service of an SI document (TS 102 818) as another programme-guide generator wrote it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiService {
    /// from its first DAB bearer ("dab:<gcc>.<eid>.<sid>.<scids>")
    pub sid: u32,
    pub eid: Option<u16>,
    pub short_name: Option<String>,
    pub medium_name: Option<String>,
    pub long_name: Option<String>,
    pub description: Option<String>,
    /// (url as written, width, height)
    pub logos: Vec<(String, u32, u32)>,
    /// web addresses of its streams (`<bearer id="http…">`)
    pub streams: Vec<String>,
}

/// The services of an SI.xml (ODR-SPI-Generator, hybridspi, a RadioDNS server).
pub fn parse_si(xml: &str) -> Vec<SiService> {
    let mut out = Vec::new();
    for block in xml.split("<service").skip(1) {
        if !block.starts_with(|c: char| c.is_whitespace() || c == '>') {
            continue;
        }
        let block = block.split("</service>").next().unwrap_or(block);
        let mut s = SiService::default();
        for t in tags(block, "bearer") {
            let Some(id) = attr(t, "id") else { continue };
            if let Some(rest) = id.strip_prefix("dab:") {
                let p: Vec<&str> = rest.split('.').collect();
                if s.sid == 0 && p.len() >= 3 {
                    s.sid = u32::from_str_radix(p[2], 16).unwrap_or(0);
                    s.eid = u16::from_str_radix(p[1], 16).ok();
                }
            } else if id.starts_with("http") {
                s.streams.push(id);
            }
        }
        if s.sid == 0 {
            continue;
        }
        s.short_name = element_text(block, "shortName");
        s.medium_name = element_text(block, "mediumName");
        s.long_name = element_text(block, "longName");
        s.description = element_text(block, "shortDescription").or_else(|| element_text(block, "longDescription"));
        for t in tags(block, "multimedia") {
            let Some(url) = attr(t, "url") else { continue };
            let size = match attr(t, "type").as_deref() {
                Some("logo_colour_square") => Some((32, 32)),
                Some("logo_colour_rectangle") => Some((112, 32)),
                _ => attr(t, "width").and_then(|w| w.parse().ok()).zip(attr(t, "height").and_then(|h| h.parse().ok())),
            };
            if let Some((w, h)) = size {
                s.logos.push((url, w, h));
            }
        }
        out.push(s);
    }
    out
}

#[cfg(test)]
mod si_tests {
    #[test]
    fn an_si_document_of_another_generator_reads() {
        let xml = r#"<?xml version="1.0"?><serviceInformation><services><service>
            <shortName>Radio</shortName><mediumName>Radio One</mediumName>
            <mediaDescription><shortDescription><![CDATA[The best & more]]></shortDescription></mediaDescription>
            <mediaDescription><multimedia url="logos/r1_32.png" type="logo_colour_square"/></mediaDescription>
            <mediaDescription><multimedia url="http://x/r1_320.png" width="320" height="240" mimeValue="image/png"/></mediaDescription>
            <bearer id="dab:ce1.c181.c221.0" cost="20"/><bearer id="http://stream.example/r1.mp3" cost="100"/>
          </service><serviceProvider/></services></serviceInformation>"#;
        let s = super::parse_si(xml);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].sid, s[0].eid), (0xC221, Some(0xC181)));
        assert_eq!(s[0].medium_name.as_deref(), Some("Radio One"));
        assert_eq!(s[0].description.as_deref(), Some("The best & more"));
        assert_eq!(s[0].logos, vec![("logos/r1_32.png".to_string(), 32, 32), ("http://x/r1_320.png".to_string(), 320, 240)]);
        assert_eq!(s[0].streams, ["http://stream.example/r1.mp3"]);
    }
}
