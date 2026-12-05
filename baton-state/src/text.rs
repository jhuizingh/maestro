//! Free text as the contract stores it: as written, capped at 16 KiB of UTF-8 on a character
//! boundary, with `<field>_truncated: true` beside a capped value (state.md, "Times and text").

use serde_json::{Map, Value};

pub const CAP: usize = 16 * 1024;

/// `s` cut to at most [`CAP`] bytes on a character boundary, and whether it was cut.
pub fn cap(s: &str) -> (String, bool) {
    if s.len() <= CAP {
        return (s.to_string(), false);
    }
    let mut end = CAP;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

/// The last [`CAP`] bytes of `s`, cut on a character boundary: "the end of the last message".
pub fn tail(s: &str) -> (String, bool) {
    if s.len() <= CAP {
        return (s.to_string(), false);
    }
    let mut start = s.len() - CAP;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    (s[start..].to_string(), true)
}

/// Set the `<field>_truncated` flag in `extra`: present and `true` when capped, absent otherwise.
pub fn flag(extra: &mut Map<String, Value>, field: &str, truncated: bool) {
    let key = format!("{field}_truncated");
    if truncated {
        extra.insert(key, Value::Bool(true));
    } else {
        extra.remove(&key);
    }
}

/// Cap every string field of `obj` named in `fields`, adding the flags beside them.
pub fn cap_fields(obj: &mut Map<String, Value>, fields: &[&str]) {
    cut_fields(obj, fields, cap);
}

/// As [`cap_fields`], keeping the end of each value: where the newest text is last.
pub fn tail_fields(obj: &mut Map<String, Value>, fields: &[&str]) {
    cut_fields(obj, fields, tail);
}

fn cut_fields(obj: &mut Map<String, Value>, fields: &[&str], cut: fn(&str) -> (String, bool)) {
    for f in fields {
        if let Some(Value::String(s)) = obj.get(*f)
            && s.len() > CAP
        {
            let (c, _) = cut(s);
            obj.insert((*f).to_string(), Value::String(c));
            flag(obj, f, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_on_a_char_boundary() {
        assert_eq!(cap("short"), ("short".to_string(), false));
        let s = "é".repeat(CAP); // two bytes each
        let (c, t) = cap(&s);
        assert!(t);
        assert_eq!(c.len(), CAP);
        let s = format!("a{}", "é".repeat(CAP / 2));
        let (c, t) = cap(&s);
        assert!(t && c.len() == CAP - 1 && c.starts_with('a'));
        let (c, t) = tail(&s);
        assert!(t && c.len() == CAP && c.ends_with('é'));
    }

    #[test]
    fn flags_and_fields() {
        let mut m = Map::new();
        m.insert("text".into(), Value::String("x".repeat(CAP + 3)));
        m.insert("other".into(), Value::String("x".repeat(CAP + 3)));
        cap_fields(&mut m, &["text", "missing"]);
        assert_eq!(m["text"].as_str().unwrap().len(), CAP);
        assert_eq!(m["text_truncated"], true);
        assert!(!m.contains_key("other_truncated"));
        flag(&mut m, "text", false);
        assert!(!m.contains_key("text_truncated"));
    }
}
