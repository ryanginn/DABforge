//! Parser for the boost::property_tree INFO format used by ODR-DabMux configs:
//! `key value`, `key value { children }`, `; comments`, quoted strings with escapes.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    pub key: String,
    pub value: String,
    pub children: Vec<Node>,
    pub line: usize,
}

impl Node {
    pub fn child(&self, key: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.key == key)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.child(key).map(|c| c.value.as_str())
    }

    pub fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.key == key)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Open,
    Close,
    Newline,
}

fn tokenize(text: &str) -> Result<Vec<(Tok, usize)>, String> {
    let mut out = Vec::new();
    let mut line = 1;
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            '\n' => {
                chars.next();
                out.push((Tok::Newline, line));
                line += 1;
            }
            c if c.is_whitespace() => {
                chars.next();
            }
            ';' => {
                while chars.peek().is_some_and(|&c| c != '\n') {
                    chars.next();
                }
            }
            '{' => {
                chars.next();
                out.push((Tok::Open, line));
            }
            '}' => {
                chars.next();
                out.push((Tok::Close, line));
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None | Some('\n') => return Err(format!("line {line}: unterminated string")),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('0') => s.push('\0'),
                            Some(other) => s.push(other),
                            None => return Err(format!("line {line}: unterminated string")),
                        },
                        Some(ch) => s.push(ch),
                    }
                }
                out.push((Tok::Word(s), line));
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, '{' | '}' | ';' | '"') {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                out.push((Tok::Word(s), line));
            }
        }
    }
    Ok(out)
}

pub fn parse(text: &str) -> Result<Node, String> {
    let toks = tokenize(text)?;
    let mut pos = 0;
    let children = parse_block(&toks, &mut pos, false)?;
    Ok(Node { children, ..Default::default() })
}

fn skip_newlines(toks: &[(Tok, usize)], mut pos: usize) -> usize {
    while matches!(toks.get(pos), Some((Tok::Newline, _))) {
        pos += 1;
    }
    pos
}

fn parse_block(toks: &[(Tok, usize)], pos: &mut usize, nested: bool) -> Result<Vec<Node>, String> {
    let mut nodes = Vec::new();
    loop {
        *pos = skip_newlines(toks, *pos);
        match toks.get(*pos) {
            None if nested => return Err("missing '}' at the end of the file".into()),
            None => return Ok(nodes),
            Some((Tok::Close, line)) => {
                if !nested {
                    return Err(format!("line {line}: '}}' without '{{'"));
                }
                *pos += 1;
                return Ok(nodes);
            }
            Some((Tok::Open, line)) => return Err(format!("line {line}: '{{' without a key")),
            Some((Tok::Newline, _)) => unreachable!("skipped above"),
            Some((Tok::Word(key), line)) => {
                let (key, line) = (key.clone(), *line);
                *pos += 1;
                let mut value = String::new();
                if let Some((Tok::Word(v), _)) = toks.get(*pos) {
                    value = v.clone();
                    *pos += 1;
                }
                // a block opens on the same line or on the next one
                let look = skip_newlines(toks, *pos);
                let children = if matches!(toks.get(look), Some((Tok::Open, _))) {
                    *pos = look + 1;
                    parse_block(toks, pos, true)?
                } else {
                    Vec::new()
                };
                nodes.push(Node { key, value, children, line });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_odr_style() {
        let text = r#"
; comment
general {
    dabmode 1
    managementport 12720 ; trailing comment
}
ensemble
{
    id 0x3001
    label "Test \"Mux\""
}
components {
    c1 {
        user-applications {
            userapp "slideshow"
            userapp "spi"
        }
    }
}
"#;
        let root = parse(text).unwrap();
        assert_eq!(root.child("general").unwrap().get("managementport"), Some("12720"));
        let ens = root.child("ensemble").unwrap();
        assert_eq!(ens.get("id"), Some("0x3001"));
        assert_eq!(ens.get("label"), Some("Test \"Mux\""));
        let apps: Vec<&str> = root.child("components").unwrap().children[0].child("user-applications").unwrap().all("userapp").map(|n| n.value.as_str()).collect();
        assert_eq!(apps, ["slideshow", "spi"]);
    }

    #[test]
    fn reports_errors() {
        assert!(parse("a {\n b 1\n").is_err());
        assert!(parse("}\n").is_err());
        assert!(parse("label \"open\n").is_err());
    }
}
