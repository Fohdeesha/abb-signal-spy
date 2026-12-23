#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub class: String,
    pub title: String,
    pub depth: usize,
    pub spans: Vec<(String, String)>,
    pub links: Vec<(String, String)>,
}

impl Item {
    pub fn span(&self, class: &str) -> Option<&str> {
        self.spans.iter().find(|(c, _)| c == class).map(|(_, v)| v.as_str())
    }
    pub fn link(&self, rel: &str) -> Option<&str> {
        self.links.iter().find(|(r, _)| r == rel).map(|(_, h)| h.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc {
    pub items: Vec<Item>,
    pub spans: Vec<(String, String)>,
    pub links: Vec<(String, String)>,
}

impl Doc {
    pub fn link(&self, rel: &str) -> Option<&str> {
        self.links.iter().find(|(r, _)| r == rel).map(|(_, h)| h.as_str())
    }
    pub fn of_class<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
        self.items.iter().filter(move |i| i.class == class)
    }
    pub fn status(&self) -> Option<Status> {
        let msg = self.spans.iter().find(|(c, _)| c == "msg").map(|(_, v)| v.clone());
        let code = self.spans.iter().find(|(c, _)| c == "code").and_then(|(_, v)| v.trim().parse().ok());
        if msg.is_none() && code.is_none() {
            return None;
        }
        Some(Status { code, msg: msg.unwrap_or_default() })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: Option<i64>,
    pub msg: String,
}

impl Status {
    pub fn icode(&self) -> Option<i64> {
        icode(&self.msg)
    }
}

pub fn icode(msg: &str) -> Option<i64> {
    let at = msg.rfind("icode:")? + "icode:".len();
    let rest = msg[at..].trim_start();
    let end = rest.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))).map(|(i, _)| i).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let Some(end) = after.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let name = &after[1..end];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Tag<'a> {
    name: &'a str,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(&'a str, &'a str)>,
}

fn tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"') | (None, '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_tag(inner: &str) -> Option<Tag<'_>> {
    let mut s = inner.trim();
    let closing = s.starts_with('/');
    if closing {
        s = s[1..].trim_start();
    }
    let self_closing = s.ends_with('/');
    if self_closing {
        s = s[..s.len() - 1].trim_end();
    }
    let name_end = s.find(|c: char| c.is_whitespace()).unwrap_or(s.len());
    let name = &s[..name_end];
    if name.is_empty() || name.starts_with('!') || name.starts_with('?') {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = s[name_end..].trim_start();
    while !rest.is_empty() {
        let key_end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
        let key = &rest[..key_end];
        rest = rest[key_end..].trim_start();
        if !rest.starts_with('=') {
            if !key.is_empty() {
                attrs.push((key, ""));
            }
            if key.is_empty() {
                rest = rest.get(1..).unwrap_or("").trim_start();
            }
            continue;
        }
        rest = rest[1..].trim_start();
        let (value, after) = match rest.chars().next() {
            Some(q) if q == '"' || q == '\'' => match rest[1..].find(q) {
                Some(e) => (&rest[1..1 + e], &rest[2 + e..]),
                None => (&rest[1..], ""),
            },
            _ => {
                let e = rest.find(char::is_whitespace).unwrap_or(rest.len());
                (&rest[..e], &rest[e..])
            }
        };
        attrs.push((key, value));
        rest = after.trim_start();
    }
    Some(Tag { name, closing, self_closing, attrs })
}

fn attr<'a>(t: &Tag<'a>, key: &str) -> &'a str {
    t.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| *v).unwrap_or("")
}

pub fn parse(text: &str) -> Doc {
    let mut doc = Doc::default();
    let mut open: Vec<usize> = Vec::new();
    let mut span: Option<(String, String, usize)> = None;
    let mut pos = 0usize;
    while pos < text.len() {
        let Some(lt) = text[pos..].find('<').map(|i| i + pos) else {
            if let Some((_, buf, _)) = span.as_mut() {
                buf.push_str(&text[pos..]);
            }
            break;
        };
        if let Some((_, buf, _)) = span.as_mut() {
            buf.push_str(&text[pos..lt]);
        }
        if text[lt..].starts_with("<!--") {
            pos = text[lt..].find("-->").map(|e| lt + e + 3).unwrap_or(text.len());
            continue;
        }
        let Some(gt) = tag_end(&text[lt + 1..]).map(|e| lt + 1 + e) else { break };
        pos = gt + 1;
        let Some(tag) = parse_tag(&text[lt + 1..gt]) else { continue };
        let name = tag.name.to_ascii_lowercase();
        match (name.as_str(), tag.closing) {
            ("li", false) => {
                doc.items.push(Item { class: unescape(attr(&tag, "class")), title: unescape(attr(&tag, "title")), depth: open.len(), ..Item::default() });
                if !tag.self_closing {
                    open.push(doc.items.len() - 1);
                }
            }
            ("li", true) => {
                open.pop();
            }
            ("span", false) => {
                let class = unescape(attr(&tag, "class"));
                if tag.self_closing {
                    put_span(&mut doc, &open, class, String::new());
                } else {
                    span = Some((class, String::new(), open.len()));
                }
            }
            ("span", true) => {
                if let Some((class, buf, _)) = span.take() {
                    put_span(&mut doc, &open, class, unescape(buf.trim()));
                }
            }
            ("a", false) => {
                let link = (unescape(attr(&tag, "rel")), unescape(attr(&tag, "href")));
                match open.last() {
                    Some(&i) => doc.items[i].links.push(link),
                    None => doc.links.push(link),
                }
            }
            _ => {}
        }
    }
    doc
}

fn put_span(doc: &mut Doc, open: &[usize], class: String, value: String) {
    match open.last() {
        Some(&i) => doc.items[i].spans.push((class, value)),
        None => doc.spans.push((class, value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFUSED: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><base href="https://127.0.0.1:91/"/></head><body><div class="status"><span class="code">-1073414146</span><span class="msg">rws_resource_infostream.cpp[121] Failed to define stream code:-1073414146 icode:-50228</span></div></body></html>"#;

    const SUBSCRIBED: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"> <head><base href="https://127.0.0.1:91/"/> </head> <body>  <div class="state"><a href="subscription/70" rel="group"></a><a href="wss://127.0.0.1:91/poll/70" rel="self"></a> </div> </body></html>"#;

    const SYSTEM: &str = r#"<html><body><div class="state"><a href="" rel="self"></a><ul> <li class="sys-system" title="system"><span class="major">7</span><span class="minor">21</span><span class="rwversion">7.21.2+383</span> <span class="sysid">{AC0691EB-91EC-422F-8576-C9FF6697BA11}</span> </li> <li class="sys-options-li" title="options"> <a href="options" rel="self"></a> <ul> <li class="sys-option" title="0"> <span class="option">RobotControl Base</span> </li> <li class="sys-option" title="1"> <span class="option">3024-1 EtherNet/IP &amp; more</span> </li> </ul> </li></ul></div></body></html>"#;

    #[test]
    fn a_refusal_gives_its_code_message_and_inner_code() {
        let d = parse(REFUSED);
        let s = d.status().unwrap();
        assert_eq!(s.code, Some(-1_073_414_146));
        assert_eq!(s.icode(), Some(-50228));
        assert!(s.msg.contains("Failed to define stream"));
        assert!(d.items.is_empty());
    }

    #[test]
    fn a_subscription_answer_gives_its_group_link() {
        let d = parse(SUBSCRIBED);
        assert_eq!(d.link("group"), Some("subscription/70"));
        assert_eq!(d.link("self"), Some("wss://127.0.0.1:91/poll/70"));
        assert!(d.status().is_none());
    }

    #[test]
    fn nested_lists_keep_each_value_with_its_own_item() {
        let d = parse(SYSTEM);
        let sys = d.of_class("sys-system").next().unwrap();
        assert_eq!(sys.span("rwversion"), Some("7.21.2+383"));
        assert_eq!(sys.span("major"), Some("7"));
        let opts: Vec<_> = d.of_class("sys-option").map(|i| i.span("option").unwrap().to_string()).collect();
        assert_eq!(opts, ["RobotControl Base", "3024-1 EtherNet/IP & more"]);
        let holder = d.of_class("sys-options-li").next().unwrap();
        assert_eq!(holder.link("self"), Some("options"));
        assert!(holder.spans.is_empty());
        assert_eq!(d.of_class("sys-option").next().unwrap().depth, 1);
    }

    #[test]
    fn spaced_and_unquoted_attributes_and_self_closing_tags() {
        let d = parse(r#"<li class=ms-mechunit title="ROB_1"><a href= "" rel="self"/><span class="axes">6</span><span class="empty"/></li>"#);
        let i = &d.items[0];
        assert_eq!((i.class.as_str(), i.title.as_str()), ("ms-mechunit", "ROB_1"));
        assert_eq!(i.link("self"), Some(""));
        assert_eq!(i.span("axes"), Some("6"));
        assert_eq!(i.span("empty"), Some(""));
    }

    #[test]
    fn entities_and_odd_ampersands() {
        assert_eq!(unescape("a &amp; b &lt;c&gt; &quot;d&quot; &apos;e&apos; &#65;&#x42; & plain &bogus; &"), "a & b <c> \"d\" 'e' AB & plain &bogus; &");
    }

    #[test]
    fn inner_codes_with_any_spacing() {
        assert_eq!(icode("x code:-1 icode:-304"), Some(-304));
        assert_eq!(icode("icode: 400"), Some(400));
        assert_eq!(icode("icode:-1"), Some(-1));
        assert_eq!(icode("no code here"), None);
        assert_eq!(icode("icode:"), None);
    }

    #[test]
    fn hostile_text_never_panics() {
        let samples = ["<", "<<<>>>", "<li", "<li class=\"x", "</li></li></ul>", "<span>no end", "<a href='x' rel=", "&#xFFFFFFFF;&#99999999999;", "<li title=\"é\">ü<span class=\"é\">ß</span>", "<!-- never closed"];
        for s in samples {
            let _ = parse(s);
        }
        let mut x: u64 = 0x1234_5678;
        for _ in 0..2000 {
            let mut s = String::new();
            for _ in 0..(x % 64) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                s.push(['<', '>', '/', 'l', 'i', ' ', '"', '=', 's', 'p', 'a', 'n', '&', ';', 'é', '#'][(x % 16) as usize]);
            }
            let _ = parse(&s);
            let _ = unescape(&s);
            let _ = icode(&s);
        }
    }
}
