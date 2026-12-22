//! One entry in a settings file: finding it, and putting one in without
//! disturbing anything else in the file.
//!
//! Two kinds of file, told by name: `NAME=value` lines (`.env` and its
//! relatives) and JSON, where an entry inside another is `outer/inner`. Any
//! other kind is only ever sent whole. Edits are made to the text rather than
//! by writing the file out again, so comments, order and spacing stay; and
//! what an edit made is read again before anyone is given it.
//!
//! **No error here quotes a value**, because a session reads them.

use std::io;
use std::ops::Range;
use std::path::Path;

use serde_json::Value;

use super::fail;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Env,
    Json,
}

/// What an entry holds. `raw` is how a `NAME=value` file spelled it: programs
/// differ over quoting, so between two such files the spelling goes across
/// untouched.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub raw: Option<String>,
}

/// Whether this name is one of the `.env` family.
pub fn is_env(name: &str) -> bool {
    let name = name.to_lowercase();
    name == ".env" || name == ".envrc" || name.starts_with(".env.") || name.ends_with(".env")
}

impl Kind {
    pub fn of(path: &Path) -> io::Result<Kind> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if is_env(&name) {
            Ok(Kind::Env)
        } else if name.to_lowercase().ends_with(".json") {
            Ok(Kind::Json)
        } else {
            fail(format!(
                "one entry can only be read from or put in a .env or .json file, and {name} is \
                 neither; it can be sent whole"
            ))
        }
    }

    /// What a file of this kind says when there is nothing in it.
    pub fn blank(self) -> &'static str {
        match self {
            Kind::Env => "",
            Kind::Json => "{}\n",
        }
    }

    /// The entries' names, and never what they hold.
    pub fn names(self, text: &str) -> io::Result<Vec<String>> {
        let text = unmarked(text);
        Ok(match self {
            Kind::Env => lines(text).into_iter().map(|l| l.name).collect(),
            Kind::Json => {
                let mut names = Vec::new();
                leaves(&parse(text)?, "", &mut names);
                names
            }
        })
    }

    pub fn get(self, text: &str, name: &str) -> io::Result<Option<Entry>> {
        let text = unmarked(text);
        match self {
            Kind::Env => Ok(line(text, name).map(|l| {
                let raw = &text[l.raw];
                Entry {
                    value: meaning(raw),
                    raw: Some(raw.to_string()),
                }
            })),
            Kind::Json => {
                let whole = parse(text)?;
                let mut at = &whole;
                for key in keys(name)? {
                    match at.get(key) {
                        Some(inner) => at = inner,
                        None => return Ok(None),
                    }
                }
                match at {
                    Value::String(value) => Ok(Some(Entry {
                        value: value.clone(),
                        raw: None,
                    })),
                    _ => fail(format!("{name} is there, but it is not a piece of text")),
                }
            }
        }
    }

    /// The text with this entry in it.
    pub fn set(self, whole: &str, name: &str, entry: &Entry) -> io::Result<String> {
        let text = unmarked(whole);
        let mark = &whole[..whole.len() - text.len()];
        let new = match self {
            Kind::Env => set_line(text, name, entry)?,
            Kind::Json => set_json(text, &keys(name)?, &entry.value)?,
        };
        if self.get(&new, name)?.map(|e| e.value).as_ref() != Some(&entry.value) {
            return fail(format!(
                "{name} could not be written in that file so that it reads back the same"
            ));
        }
        Ok(format!("{mark}{new}"))
    }
}

fn unmarked(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

// ---- NAME=value ----

struct Line {
    name: String,
    raw: Range<usize>,
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn lines(text: &str) -> Vec<Line> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = text[at..].find('\n').map_or(text.len(), |n| at + n);
        let mut next = end + 1;
        let said = &text[at..end];
        if let Some(equals) = said.find('=') {
            let name = said[..equals].trim();
            let name = name.strip_prefix("export ").unwrap_or(name).trim();
            if is_name(name) {
                let rest = &said[equals + 1..];
                let from = at + equals + 1 + (rest.len() - rest.trim_start().len());
                let to = match closing(&text[from..]) {
                    Some(len) => {
                        let to = from + len;
                        next = text[to..].find('\n').map_or(text.len(), |n| to + n + 1);
                        to
                    }
                    None => from + bare(&text[from..end]),
                };
                let name = name.to_string();
                found.push(Line {
                    name,
                    raw: from..to,
                });
            }
        }
        at = next;
    }
    found
}

/// The entry with this name: the last, which is the one that counts.
fn line(text: &str, name: &str) -> Option<Line> {
    lines(text).into_iter().rfind(|l| l.name == name)
}

/// How long the quoted value at the start of `text` is, quotes and all. It may
/// run over several lines.
fn closing(text: &str) -> Option<usize> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' if quote == '"' => escaped = true,
            c if c == quote => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// How long a value without quotes is: to the end of the line, or a comment.
fn bare(said: &str) -> usize {
    let said = if said.starts_with('#') { "" } else { said };
    let end = [" #", "\t#"].iter().filter_map(|c| said.find(c)).min();
    said[..end.unwrap_or(said.len())].trim_end().len()
}

fn meaning(raw: &str) -> String {
    let inner = |q: char| {
        raw.strip_prefix(q)
            .and_then(|r| r.strip_suffix(q))
            .map(str::to_string)
    };
    if closing(raw) != Some(raw.len()) {
        return raw.to_string();
    }
    if let Some(plain) = inner('\'') {
        return plain;
    }
    let Some(text) = inner('"') else {
        return raw.to_string();
    };
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c @ ('"' | '\\' | '$' | '`')) => out.push(c),
            Some(c) => out.extend(['\\', c]),
            None => out.push('\\'),
        }
    }
    out
}

/// A spelling every reader of these files takes the same way, if there is one.
fn spelled(value: &str) -> io::Result<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:@%+,=".contains(c);
    if value.chars().all(plain) {
        return Ok(value.to_string());
    }
    if !value.contains(['\'', '\n', '\r']) {
        return Ok(format!("'{value}'"));
    }
    if !value.contains(['"', '\\', '$', '`']) {
        let value = value.replace('\r', "\\r").replace('\n', "\\n");
        return Ok(format!("\"{value}\""));
    }
    fail("what it holds has no spelling every program reads the same way in that kind of file")
}

fn set_line(text: &str, name: &str, entry: &Entry) -> io::Result<String> {
    if !is_name(name) {
        return fail(format!("{name} is not a name that kind of file can hold"));
    }
    let raw = match &entry.raw {
        Some(raw) => raw.clone(),
        None => spelled(&entry.value)?,
    };
    if let Some(old) = line(text, name) {
        return Ok(format!(
            "{}{raw}{}",
            &text[..old.raw.start],
            &text[old.raw.end..]
        ));
    }
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        end
    };
    Ok(format!("{text}{gap}{name}={raw}{end}"))
}

// ---- JSON ----

fn parse(text: &str) -> io::Result<Value> {
    // Not the reader's own words: they can quote what they tripped over.
    let whole: Value = serde_json::from_str(text).map_err(|e| {
        io::Error::other(format!(
            "that file is not plain JSON (line {}), so it was left alone",
            e.line()
        ))
    })?;
    if whole.is_object() {
        Ok(whole)
    } else {
        fail("that JSON file is not a set of named entries")
    }
}

fn keys(name: &str) -> io::Result<Vec<&str>> {
    let keys: Vec<&str> = name.split('/').collect();
    if keys.iter().any(|k| k.is_empty()) {
        return fail(format!("{name:?} is not the name of an entry"));
    }
    Ok(keys)
}

fn leaves(at: &Value, above: &str, names: &mut Vec<String>) {
    let Value::Object(entries) = at else {
        if at.is_string() {
            names.push(above.to_string());
        }
        return;
    };
    for (key, inner) in entries {
        let name = if above.is_empty() {
            key.clone()
        } else {
            format!("{above}/{key}")
        };
        leaves(inner, &name, names);
    }
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn set_json(text: &str, keys: &[&str], value: &str) -> io::Result<String> {
    let mut want = parse(text)?;
    let mut at = text.len() - text.trim_start().len();
    let mut new = None;
    for (n, key) in keys.iter().enumerate() {
        let last = n + 1 == keys.len();
        let object = Object::at(text, at);
        match object.find(key) {
            Some(old) if last => {
                new = Some(format!(
                    "{}{}{}",
                    &text[..old.start],
                    quoted(value),
                    &text[old.end..]
                ));
            }
            Some(inner) if text[inner.start..].starts_with('{') => at = inner.start,
            Some(_) => return fail(format!("{key} is there, but nothing can be put inside it")),
            None => {
                let mut entry = quoted(value);
                for key in keys[n + 1..].iter().rev() {
                    entry = format!("{{{}: {entry}}}", quoted(key));
                }
                let entry = format!("{}: {entry}", quoted(key));
                let (at, entry) = match object.entries.last() {
                    Some((_, last)) => (last.end, format!(",{}{entry}", object.lead)),
                    None => (at + 1, entry),
                };
                new = Some(format!("{}{entry}{}", &text[..at], &text[at..]));
                break;
            }
        }
    }
    let new = new.unwrap_or_default();
    // The whole file as it should now read, against the text just made.
    let mut spot = &mut want;
    for key in keys {
        if spot.is_null() {
            *spot = Value::Object(serde_json::Map::new());
        }
        spot = match spot.as_object_mut() {
            Some(entries) => entries.entry(*key).or_insert(Value::Null),
            None => return fail(format!("nothing can be put inside {key}")),
        };
    }
    *spot = Value::from(value);
    if parse(&new)? != want {
        return fail("that file could not be changed without disturbing the rest of it");
    }
    Ok(new)
}

/// One object in a text already known to be good JSON.
struct Object {
    entries: Vec<(String, Range<usize>)>,
    /// The space before the first entry, for one more to be set out the same.
    lead: String,
}

impl Object {
    fn at(text: &str, open: usize) -> Object {
        let bytes = text.as_bytes();
        let space = |mut i: usize| {
            while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            i
        };
        let mut entries = Vec::new();
        let first = space(open + 1);
        let mut i = first;
        while bytes.get(i) == Some(&b'"') {
            let end = value_end(bytes, i);
            let name = serde_json::from_str(&text[i..end]).unwrap_or_default();
            let from = space(space(end) + 1);
            let to = value_end(bytes, from);
            entries.push((name, from..to));
            i = space(to);
            if bytes.get(i) != Some(&b',') {
                break;
            }
            i = space(i + 1);
        }
        let lead = text[open + 1..first].to_string();
        Object { entries, lead }
    }

    /// The last by that name, which is the one that counts.
    fn find(&self, key: &str) -> Option<Range<usize>> {
        let found = self.entries.iter().rfind(|(name, _)| name == key)?;
        Some(found.1.clone())
    }
}

fn value_end(bytes: &[u8], from: usize) -> usize {
    let (mut depth, mut inside, mut escaped) = (0_usize, false, false);
    for (i, b) in bytes.iter().enumerate().skip(from) {
        if inside {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => {
                    inside = false;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => inside = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return i,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b',' if depth == 0 => return i,
            b if b.is_ascii_whitespace() && depth == 0 => return i,
            _ => {}
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(value: &str) -> Entry {
        Entry {
            value: value.into(),
            raw: None,
        }
    }

    #[test]
    fn a_line_is_read_however_it_was_quoted() {
        let text = "\u{feff}# A=no\r\nA=one # note\r\nexport B = \"two \\\"x\\\"\\n\" # c\r\n\
                    C='it # is'\nKEY=\"-----BEGIN\nD=inside\n-----END\"\nE=\nA=last\nF='open\n";
        let get = |name: &str| Kind::Env.get(text, name).unwrap().map(|e| e.value);
        assert_eq!(get("A").unwrap(), "last");
        assert_eq!(get("B").unwrap(), "two \"x\"\n");
        assert_eq!(get("C").unwrap(), "it # is");
        assert_eq!(get("KEY").unwrap(), "-----BEGIN\nD=inside\n-----END");
        assert_eq!(get("E").unwrap(), "");
        assert_eq!(get("F").unwrap(), "'open");
        assert!(get("D").is_none());
        let names = Kind::Env.names(text).unwrap();
        assert_eq!(names, ["A", "B", "C", "KEY", "E", "A", "F"]);
    }

    #[test]
    fn a_line_goes_in_and_the_rest_stays() {
        let text = "# keep\r\nexport A=\"old\" # note\r\nB=2";
        let set = |name: &str, entry: &Entry| Kind::Env.set(text, name, entry).unwrap();
        let raw = Entry {
            value: "n$w".into(),
            raw: Some("\"n$w\"".into()),
        };
        assert_eq!(
            set("A", &raw),
            "# keep\r\nexport A=\"n$w\" # note\r\nB=2",
            "its spelling came across"
        );
        assert_eq!(set("C", &plain("a b")), format!("{text}\r\nC='a b'\r\n"));
        for value in ["it's", "a\nb", "p@ss#1", "$x\\", "", "日本"] {
            let new = set("C", &plain(value));
            let back = Kind::Env.get(&new, "C").unwrap().unwrap();
            assert_eq!(back.value, value);
        }
        let odd = Kind::Env.set(text, "C", &plain("a'$b\"")).unwrap_err();
        assert!(!odd.to_string().contains("$b"), "{odd}");
        assert!(Kind::Env.set(text, "A B", &plain("x")).is_err());
    }

    #[test]
    fn json_is_changed_in_one_place_only() {
        let text = "{\n  \"z\": 1.50,\n  \"in\": {\"a\": \"}\\\"\", \"b\": [1, {\"c\": 2}]},\n  \
                    \"last\": null\n}\n";
        let set = |name: &str| Kind::Json.set(text, name, &plain("s\"x"));
        assert_eq!(
            set("in/a").unwrap(),
            text.replace("\"}\\\"\"", "\"s\\\"x\"")
        );
        assert_eq!(
            set("new").unwrap(),
            text.replace("null", "null,\n  \"new\": \"s\\\"x\"")
        );
        assert!(set("in/deep/er").unwrap().contains("\"er\": \"s\\\"x\""));
        assert!(set("z/a").is_err());
        assert!(set("in//a").is_err());
        assert!(Kind::Json.get(text, "z").is_err());
        assert_eq!(Kind::Json.names(text).unwrap(), ["in/a"]);
        assert_eq!(
            Kind::Json.set("{}\n", "a/b", &plain("x")).unwrap(),
            "{\"a\": {\"b\": \"x\"}}\n"
        );
        let bad = Kind::Json.get("{\"a\": hunter2}", "a").err().unwrap();
        assert!(!bad.to_string().contains("hunter2"));
    }
}
