//! Journaline (ETSI TS 102 979) from RSS feeds: a root menu with one entry per feed, a menu of the
//! newest items of each feed, one plain text object per item. Objects go into MSC data groups and
//! 24..96-byte packets (packet mode), the whole carousel as one buffer the mux loops.

use std::collections::HashMap;
use std::time::Duration;

use dabforge_pad::crc::crc16;

const TYPE_MENU: u8 = 1;
const TYPE_TEXT: u8 = 2;
const MAX_OBJECT: usize = 4092;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub text: String,
}

fn unescape(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(s);
    // tags out, entities in
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&nbsp;", " ").replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = s.find(&format!("<{name}"))?;
    let start = open + s[open..].find('>')? + 1;
    let end = start + s[start..].find(&format!("</{name}>"))?;
    Some(&s[start..end])
}

/// Items of an RSS 2.0 (or Atom) document.
pub fn parse_rss(xml: &str) -> (String, Vec<Item>) {
    let channel_title = tag(xml, "title").map(unescape).unwrap_or_default();
    let mut items = Vec::new();
    let (open, close) = if xml.contains("<item") { ("<item", "</item>") } else { ("<entry", "</entry>") };
    let mut rest = xml;
    while let Some(i) = rest.find(open) {
        let Some(j) = rest[i..].find(close) else { break };
        let block = &rest[i..i + j];
        let title = tag(block, "title").map(unescape).unwrap_or_default();
        let text = tag(block, "description").or_else(|| tag(block, "content:encoded")).or_else(|| tag(block, "summary")).or_else(|| tag(block, "content")).map(unescape).unwrap_or_default();
        if !title.is_empty() {
            items.push(Item { title, text });
        }
        rest = &rest[i + j + close.len()..];
    }
    (channel_title, items)
}

fn clean(s: &str) -> Vec<u8> {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().as_bytes().to_vec()
}

fn object(id: u16, kind: u8, static_flag: bool, rev: u8, content: &[u8]) -> Vec<u8> {
    let mut o = vec![(id >> 8) as u8, id as u8, (kind << 5) | (u8::from(static_flag) << 4) | (rev & 7)];
    o.extend_from_slice(content);
    o
}

fn menu(title: &str, entries: &[(u16, String)]) -> Vec<u8> {
    let mut c = vec![0x01];
    c.extend(clean(title));
    for (target, label) in entries.iter().take(32) {
        c.push(0x02);
        c.extend_from_slice(&target.to_be_bytes());
        c.extend(clean(label));
    }
    c
}

fn text(title: &str, body: &str) -> Vec<u8> {
    let mut c = vec![0x01];
    c.extend(clean(title));
    c.push(0x03);
    let room = MAX_OBJECT - 3 - c.len();
    let mut b = clean(if body.is_empty() { title } else { body });
    if b.len() > room {
        let mut cut = room.saturating_sub(4);
        while cut > 0 && !String::from_utf8_lossy(&b[..cut]).ends_with(' ') {
            cut -= 1;
        }
        b.truncate(cut);
        b.extend("…".as_bytes());
    }
    c.extend(b);
    c
}

pub struct Packetizer {
    pub address: u16,
    /// 24, 48, 72 or 96
    pub packet_len: usize,
    dg_ci: u8,
    pk_ci: u8,
}

impl Packetizer {
    pub fn new(address: u16, packet_len: usize) -> Self {
        Self { address, packet_len, dg_ci: 0, pk_ci: 0 }
    }

    /// MSC data group without segmentation: header, object, CRC.
    pub fn data_group(&mut self, obj: &[u8]) -> Vec<u8> {
        let mut dg = vec![0x40, (self.dg_ci & 0x0F) << 4];
        self.dg_ci = self.dg_ci.wrapping_add(1);
        dg.extend_from_slice(obj);
        let c = crc16(&dg);
        dg.extend_from_slice(&c.to_be_bytes());
        dg
    }

    /// Packets (EN 300 401 clause 5.3.2) carrying one data group.
    pub fn packets(&mut self, dg: &[u8]) -> Vec<u8> {
        let room = self.packet_len - 5;
        let chunks: Vec<&[u8]> = dg.chunks(room).collect();
        let mut out = Vec::new();
        for (i, ch) in chunks.iter().enumerate() {
            let fl: u8 = if chunks.len() == 1 {
                0b11
            } else if i == 0 {
                0b10
            } else if i == chunks.len() - 1 {
                0b01
            } else {
                0b00
            };
            let mut p = vec![(((self.packet_len / 24 - 1) as u8) << 6) | ((self.pk_ci & 3) << 4) | (fl << 2) | ((self.address >> 8) as u8 & 0x03), self.address as u8, ch.len() as u8 & 0x7F];
            self.pk_ci = self.pk_ci.wrapping_add(1);
            p.extend_from_slice(ch);
            p.resize(self.packet_len - 2, 0);
            let c = crc16(&p);
            p.extend_from_slice(&c.to_be_bytes());
            out.extend(p);
        }
        out
    }
}

/// Builds the carousel from feeds; revisions follow content changes.
pub struct Journaline {
    pub title: String,
    pub feeds: Vec<(String, String)>,
    pub items_per_feed: usize,
    revs: HashMap<u16, (u64, u8)>,
    pk: Packetizer,
    agent: ureq::Agent,
}

fn hash(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ u64::from(x)).wrapping_mul(0x100000001b3))
}

impl Journaline {
    /// `feeds`: (menu name, RSS URL).
    pub fn new(title: &str, feeds: Vec<(String, String)>, address: u16, packet_len: usize) -> Self {
        Self {
            title: title.to_string(),
            feeds,
            items_per_feed: 20,
            revs: HashMap::new(),
            pk: Packetizer::new(address, packet_len),
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build(),
        }
    }

    fn rev(&mut self, id: u16, content: &[u8]) -> u8 {
        let h = hash(content);
        let r = match self.revs.get(&id) {
            Some((old, r)) if *old == h => *r,
            Some((_, r)) => (r + 1) & 7,
            None => 0,
        };
        self.revs.insert(id, (h, r));
        r
    }

    /// Objects of the carousel from (menu name, items) per feed.
    pub fn objects(&mut self, feeds: &[(String, Vec<Item>)]) -> Vec<Vec<u8>> {
        let mut root = Vec::new();
        let mut menus = Vec::new();
        let mut texts = Vec::new();
        let mut next_text: u16 = 0x1000;
        for (i, (name, items)) in feeds.iter().enumerate() {
            let menu_id = 0x0010 + i as u16;
            root.push((menu_id, name.clone()));
            let mut entries = Vec::new();
            for it in items.iter().take(self.items_per_feed) {
                let c = text(&it.title, &it.text);
                let r = self.rev(next_text, &c);
                texts.push(object(next_text, TYPE_TEXT, false, r, &c));
                entries.push((next_text, it.title.clone()));
                next_text += 1;
            }
            let c = menu(name, &entries);
            let r = self.rev(menu_id, &c);
            menus.push(object(menu_id, TYPE_MENU, true, r, &c));
        }
        let c = menu(&self.title, &root);
        let r = self.rev(0x0000, &c);
        let root_obj = object(0x0000, TYPE_MENU, true, r, &c);
        // menus repeated between the texts so a new listener gets around quickly
        let mut out = vec![root_obj.clone()];
        out.extend(menus.iter().cloned());
        for (i, t) in texts.into_iter().enumerate() {
            if i > 0 && i % 8 == 0 {
                out.push(root_obj.clone());
            }
            out.push(t);
        }
        out
    }

    /// The packet stream of the current feeds.
    pub fn build(&mut self) -> Vec<u8> {
        let mut feeds = Vec::new();
        for (name, url) in self.feeds.clone() {
            let items = self.agent.get(&url).call().ok().and_then(|r| r.into_string().ok()).map(|x| parse_rss(&x).1).unwrap_or_default();
            feeds.push((name, items));
        }
        let objs = self.objects(&feeds);
        let mut data = Vec::new();
        for o in objs {
            let dg = self.pk.data_group(&o);
            data.extend(self.pk.packets(&dg));
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_and_packets() {
        let xml = r#"<rss><channel><title>News</title>
            <item><title>First &amp; best</title><description><![CDATA[<p>Hello <b>world</b></p>]]></description></item>
            <item><title>Second</title><description>Plain</description></item>
        </channel></rss>"#;
        let (t, items) = parse_rss(xml);
        assert_eq!(t, "News");
        assert_eq!(items[0], Item { title: "First & best".into(), text: "Hello world".into() });
        let mut j = Journaline::new("Radio", vec![], 1, 96);
        let objs = j.objects(&[("News".into(), items)]);
        assert_eq!(objs.len(), 1 + 1 + 2);
        let dg = j.pk.data_group(&objs[0]);
        let p = j.pk.packets(&dg);
        assert_eq!(p.len() % 96, 0);
        assert_eq!(crc16(&p[..94]), u16::from_be_bytes([p[94], p[95]]));
    }
}
