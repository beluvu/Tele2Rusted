use crate::cloud::Part;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Entry {
    pub parts: Option<Vec<Part>>,
    pub size: u64,
    pub time: u64,
}
impl Entry {
    pub fn new(parts: Option<Vec<Part>>, size: u64) -> Self {
        Self {
            parts,
            size,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        }
    }
    pub fn dir(&self) -> bool {
        self.parts.is_none()
    }
}
pub type Index = BTreeMap<String, Entry>;

pub fn path(raw: &str) -> Option<String> {
    let raw = raw.strip_prefix('/')?;
    if raw.is_empty() {
        return Some(String::new());
    }
    if raw.len() > 8192 {
        return None;
    }
    let mut out = Vec::new();
    for part in raw.strip_suffix('/').unwrap_or(raw).split('/') {
        let s = percent_decode_str(part).decode_utf8().ok()?;
        let device = s.split('.').next()?.trim_end().to_ascii_uppercase();
        if s.is_empty()
            || s.ends_with(['.', ' '])
            || s.encode_utf16().count() > 255
            || s.chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            || matches!(
                device.as_str(),
                "CON" | "PRN" | "NUL" | "AUX" | "CONIN$" | "CONOUT$"
            )
            || (device.starts_with("COM") || device.starts_with("LPT"))
                && device.chars().count() == 4
                && device.ends_with(|c: char| c.is_numeric())
        {
            return None;
        }
        out.push(s)
    }
    Some(out.join("/"))
}
pub fn parent(key: &str) -> &str {
    key.rsplit_once('/').map_or("", |x| x.0)
}
pub fn can_create(idx: &Index, key: &str) -> bool {
    let p = parent(key);
    !key.is_empty()
        && (p.is_empty() || idx.get(p).is_some_and(Entry::dir))
        && !idx
            .keys()
            .any(|k| k != key && k.to_lowercase() == key.to_lowercase())
}
pub fn inside(k: &str, root: &str) -> bool {
    k == root || k.strip_prefix(root).is_some_and(|s| s.starts_with('/'))
}
pub fn relocate(idx: &mut Index, src: &str, dst: &str, copy: bool, overwrite: bool) -> bool {
    if !idx.contains_key(src)
        || src.is_empty()
        || !can_create(idx, dst)
        || inside(dst, src)
        || inside(src, dst)
    {
        return false;
    }
    if let Some(old) = idx.get(dst)
        && (!overwrite || old.dir() || idx[src].dir())
    {
        return false;
    }
    let batch: Vec<_> = idx
        .iter()
        .filter(|(k, _)| inside(k, src))
        .map(|(k, v)| (format!("{dst}{}", &k[src.len()..]), v.clone()))
        .collect();
    if !copy {
        idx.retain(|k, _| !inside(k, src))
    }
    idx.extend(batch);
    true
}
pub fn xml(idx: &Index, key: &str, children: bool) -> String {
    let mut s =
        String::from(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    let root = Entry::default();
    for (k, v) in std::iter::once(("", &root)).chain(idx.iter().map(|(k, v)| (k.as_str(), v))) {
        if k != key && !(children && !k.is_empty() && parent(k) == key) {
            continue;
        }
        let mut url = format!(
            "/{}",
            k.split('/')
                .map(|x| utf8_percent_encode(x, NON_ALPHANUMERIC).to_string())
                .collect::<Vec<_>>()
                .join("/")
        );
        let kind = if v.dir() {
            if !k.is_empty() {
                url.push('/')
            }
            "<D:collection/>"
        } else {
            ""
        };
        let time =
            httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(v.time.min(253402300799)));
        s.push_str(&format!("<D:response><D:href>{url}</D:href><D:propstat><D:prop><D:resourcetype>{kind}</D:resourcetype><D:getcontentlength>{}</D:getcontentlength><D:getlastmodified>{time}</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",v.size))
    }
    s + "</D:multistatus>"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths() {
        for p in [
            "/..",
            "/%2e%2e/x",
            "/a%2fb",
            "/a%5cb",
            "/C%3A",
            "/x//y",
            "/nul.txt",
            "/COM1",
            "/x.",
            "/%00",
            "/%ff",
        ] {
            assert_eq!(path(p), None, "{p}")
        }
        assert_eq!(path("/папка/a%20b").unwrap(), "папка/a b")
    }
    #[test]
    fn moves() {
        let mut i = Index::new();
        for k in ["a", "a/b", "ab"] {
            i.insert(k.into(), Entry::default());
        }
        assert!(!relocate(&mut i, "a", "a/new", false, true));
        assert!(relocate(&mut i, "a", "c", true, false));
        assert!(relocate(&mut i, "a", "d", false, false));
        assert!(
            i.contains_key("ab")
                && i.contains_key("c/b")
                && i.contains_key("d/b")
                && !i.contains_key("a")
        );
    }
    #[test]
    fn listing() {
        let mut i = Index::new();
        i.insert("a&b".into(), Entry::default());
        assert!(xml(&i, "", true).contains("/a%26b/"));
        assert!(!xml(&i, "", false).contains("%26"));
    }
}
