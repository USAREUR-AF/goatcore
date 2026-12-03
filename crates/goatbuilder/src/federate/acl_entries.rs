//! The entries of a goat-zenoh core configuration (config.json5) that
//! decide who may do what: `access_control.rules`, `access_control.subjects`
//! and `access_control.policies`, and the stores in
//! `plugins.storage_manager.storages`. Admission on a slot-pool role core
//! (`admit.rs`) reads them on both sides of the role's dry run, the live
//! configuration and the render, and decides by entry, never by the text of a
//! changed line: which entries are this partner's (bound by the approval),
//! which are another sovereign's (refused when they differ), and which are
//! neither (shown, not bound).
//!
//! The file is JSON5 as the role's template renders it: comments, unquoted
//! keys, single or double quoted strings with escapes, trailing commas. The
//! parser here keeps each value's line span, so a diff hunk's changed lines
//! can be placed in the entry that holds them.

use std::collections::BTreeMap;

/// The id suffixes the role's template (config.json5.j2) gives a sovereign's
/// rules, longest first so a strip takes the whole suffix.
pub const RULE_SUFFIXES: &[&str] = &[
    "-rp-w-interest",
    "-rp-r-interest",
    "-w-interest",
    "-r-interest",
    "-rp-r",
    "-rp-w",
    "-w",
    "-r",
];

/// The id suffix the template gives a sovereign's republisher subject.
pub const SUBJECT_SUFFIXES: &[&str] = &["-republisher"];

/// A sovereign id as the federation package rule has it: 2 to 16 of a-z, 0-9
/// and '-'.
pub fn valid_sovereign(id: &str) -> bool {
    (2..=16).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A certificate CN admission writes into a peering entry: A-Z, a-z, 0-9, '.'
/// and '-' only, so the template renders it into a JSON5 string unchanged.
pub fn valid_cn(cn: &str) -> bool {
    !cn.is_empty()
        && cn
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// A parsed value with the lines (1-based, inclusive) it spans.
#[derive(Debug, Clone)]
pub struct Node {
    pub lines: (usize, usize),
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    Scalar(serde_json::Value),
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        match &self.kind {
            Kind::Object(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn str(&self) -> Option<&str> {
        match &self.kind {
            Kind::Scalar(serde_json::Value::String(s)) => Some(s),
            _ => None,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match &self.kind {
            Kind::Object(m) => {
                serde_json::Value::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
            }
            Kind::Array(a) => serde_json::Value::Array(a.iter().map(Node::to_json).collect()),
            Kind::Scalar(v) => v.clone(),
        }
    }

    fn strings(&self) -> Vec<String> {
        match &self.kind {
            Kind::Array(a) => a.iter().filter_map(|n| n.str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

impl Parser<'_> {
    fn err(&self, what: &str) -> String {
        format!("line {}: {what}", self.line)
    }

    fn bump(&mut self) -> Option<u8> {
        let c = *self.s.get(self.i)?;
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn skip(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'/') => {
                    while !matches!(self.peek(), None | Some(b'\n')) {
                        self.bump();
                    }
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'*') => {
                    self.bump();
                    self.bump();
                    loop {
                        match self.bump() {
                            None => return Err(self.err("an unterminated comment")),
                            Some(b'*') if self.peek() == Some(b'/') => {
                                self.bump();
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn string(&mut self, q: u8) -> Result<String, String> {
        let mut out: Vec<u8> = Vec::new();
        loop {
            match self.bump() {
                None => return Err(self.err("an unterminated string")),
                Some(c) if c == q => break,
                Some(b'\\') => match self.bump() {
                    Some(b'n') => out.push(b'\n'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b'b') => out.push(8),
                    Some(b'f') => out.push(12),
                    Some(b'v') => out.push(11),
                    Some(b'0') => out.push(0),
                    Some(b'\n') => {}
                    Some(b'x') => {
                        let h = self.hex(2)?;
                        let mut b = [0; 4];
                        out.extend(
                            char::from_u32(h)
                                .ok_or_else(|| self.err("a bad escape"))?
                                .encode_utf8(&mut b)
                                .as_bytes(),
                        );
                    }
                    Some(b'u') => {
                        let h = self.hex(4)?;
                        let mut b = [0; 4];
                        out.extend(
                            char::from_u32(h)
                                .ok_or_else(|| self.err("a \\u escape that is not one character"))?
                                .encode_utf8(&mut b)
                                .as_bytes(),
                        );
                    }
                    Some(c) => out.push(c),
                    None => return Err(self.err("an unterminated string")),
                },
                Some(c) => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|_| self.err("a string that is not UTF-8"))
    }

    fn hex(&mut self, n: usize) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..n {
            let c = self.bump().ok_or_else(|| self.err("a short escape"))?;
            v = v * 16
                + (c as char)
                    .to_digit(16)
                    .ok_or_else(|| self.err("a bad escape"))?;
        }
        Ok(v)
    }

    fn word(&mut self) -> String {
        let st = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || b"_$+-.".contains(&c)) {
            self.bump();
        }
        String::from_utf8_lossy(&self.s[st..self.i]).into_owned()
    }

    fn value(&mut self) -> Result<Node, String> {
        self.skip()?;
        let start = self.line;
        let kind = match self.peek() {
            None => return Err(self.err("the file ends where a value is expected")),
            Some(b'{') => {
                self.bump();
                let mut m = Vec::new();
                loop {
                    self.skip()?;
                    if self.peek() == Some(b'}') {
                        self.bump();
                        break;
                    }
                    let k = match self.peek() {
                        Some(q @ (b'"' | b'\'')) => {
                            self.bump();
                            self.string(q)?
                        }
                        _ => {
                            let w = self.word();
                            if w.is_empty() {
                                return Err(self.err("a key is expected"));
                            }
                            w
                        }
                    };
                    self.skip()?;
                    if self.bump() != Some(b':') {
                        return Err(self.err("':' is expected after a key"));
                    }
                    let v = self.value()?;
                    m.push((k, v));
                    self.skip()?;
                    match self.peek() {
                        Some(b',') => {
                            self.bump();
                        }
                        Some(b'}') => {}
                        _ => return Err(self.err("',' or '}' is expected")),
                    }
                }
                Kind::Object(m)
            }
            Some(b'[') => {
                self.bump();
                let mut a = Vec::new();
                loop {
                    self.skip()?;
                    if self.peek() == Some(b']') {
                        self.bump();
                        break;
                    }
                    a.push(self.value()?);
                    self.skip()?;
                    match self.peek() {
                        Some(b',') => {
                            self.bump();
                        }
                        Some(b']') => {}
                        _ => return Err(self.err("',' or ']' is expected")),
                    }
                }
                Kind::Array(a)
            }
            Some(q @ (b'"' | b'\'')) => {
                self.bump();
                Kind::Scalar(serde_json::Value::String(self.string(q)?))
            }
            _ => {
                let w = self.word();
                Kind::Scalar(match w.as_str() {
                    "true" => serde_json::Value::Bool(true),
                    "false" => serde_json::Value::Bool(false),
                    "null" => serde_json::Value::Null,
                    _ => match serde_json::from_str::<serde_json::Value>(w.trim_start_matches('+'))
                    {
                        Ok(v @ serde_json::Value::Number(_)) => v,
                        _ => {
                            // Hex, Infinity, NaN: kept as their text.
                            if w.is_empty() {
                                return Err(self.err("a value is expected"));
                            }
                            serde_json::Value::String(format!("<{w}>"))
                        }
                    },
                })
            }
        };
        Ok(Node {
            lines: (start, self.line),
            kind,
        })
    }
}

/// Parse a JSON5 document.
pub fn parse(text: &str) -> Result<Node, String> {
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
        line: 1,
    };
    let v = p.value()?;
    p.skip()?;
    if p.peek().is_some() {
        return Err(p.err("text after the document"));
    }
    Ok(v)
}

/// Whose an entry is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// A sovereign's, by the template's id grammar or its CN.
    Sovereign(String),
    /// Named like a sovereign's (`sovereign-…`, `sovereign_from_…`) but not
    /// by the grammar, or claimed by two: never anyone's to admit.
    Unclear(String),
    /// Not a sovereign's.
    Nobody,
}

/// One entry of the configuration.
#[derive(Debug, Clone)]
pub struct Entry {
    /// `rule <id>`, `subject <id>`, `policy <subjects>`, `storage <name>`.
    pub key: String,
    /// The entry as JSON, the same for the same parsed value.
    pub canon: String,
    pub lines: (usize, usize),
    pub owner: Owner,
}

/// The sovereign a rule id (`subject` false) or subject id names by the
/// template's grammar: `sovereign-<id>` + one of the suffixes, exactly.
fn id_owner(id: &str, subject: bool) -> Owner {
    let Some(tail) = id.strip_prefix("sovereign-") else {
        return Owner::Nobody;
    };
    let base = if subject {
        SUBJECT_SUFFIXES
            .iter()
            .find_map(|s| tail.strip_suffix(s))
            .unwrap_or(tail)
    } else {
        match RULE_SUFFIXES.iter().find_map(|s| tail.strip_suffix(s)) {
            Some(b) => b,
            None => return Owner::Unclear(id.to_string()),
        }
    };
    if valid_sovereign(base) {
        Owner::Sovereign(base.to_string())
    } else {
        Owner::Unclear(id.to_string())
    }
}

fn join(a: Owner, b: Owner, what: &str) -> Owner {
    match (a, b) {
        (Owner::Nobody, o) | (o, Owner::Nobody) => o,
        (a, b) if a == b => a,
        (Owner::Unclear(x), _) | (_, Owner::Unclear(x)) => Owner::Unclear(x),
        _ => Owner::Unclear(what.to_string()),
    }
}

/// Every entry of the configuration `text`. `cns` maps each certificate CN
/// the peering declarations give (`cn`, `republisher_cn`) to its sovereign:
/// a subject that names one is that sovereign's whatever its id.
pub fn entries(text: &str, cns: &BTreeMap<String, String>) -> Result<Vec<Entry>, String> {
    let root = parse(text)?;
    let mut out: Vec<Entry> = Vec::new();
    let mut push = |key: String, n: &Node, owner: Owner| {
        let n_same = out
            .iter()
            .filter(|e| e.key == key || e.key.starts_with(&format!("{key} #")))
            .count();
        let key = if n_same == 0 {
            key
        } else {
            format!("{key} #{}", n_same + 1)
        };
        out.push(Entry {
            key,
            canon: n.to_json().to_string(),
            lines: n.lines,
            owner,
        });
    };
    let ac = root.get("access_control");
    let mut subject_owner: BTreeMap<String, Owner> = BTreeMap::new();
    if let Some(Kind::Array(a)) = ac.and_then(|a| a.get("subjects")).map(|n| &n.kind) {
        for n in a {
            let id = n.get("id").and_then(Node::str).unwrap_or("").to_string();
            let mut o = id_owner(&id, true);
            for cn in n
                .get("cert_common_names")
                .map(Node::strings)
                .unwrap_or_default()
            {
                if let Some(s) = cns.get(&cn) {
                    o = join(o, Owner::Sovereign(s.clone()), &format!("subject {id}"));
                }
            }
            subject_owner.insert(id.clone(), o.clone());
            push(format!("subject {id}"), n, o);
        }
    }
    if let Some(Kind::Array(a)) = ac.and_then(|a| a.get("rules")).map(|n| &n.kind) {
        for n in a {
            let id = n.get("id").and_then(Node::str).unwrap_or("").to_string();
            push(format!("rule {id}"), n, id_owner(&id, false));
        }
    }
    if let Some(Kind::Array(a)) = ac.and_then(|a| a.get("policies")).map(|n| &n.kind) {
        for n in a {
            let subjects = n.get("subjects").map(Node::strings).unwrap_or_default();
            let rules = n.get("rules").map(Node::strings).unwrap_or_default();
            let what = format!("policy {}", subjects.join(","));
            let mut o = Owner::Nobody;
            for s in &subjects {
                let so = subject_owner
                    .get(s)
                    .cloned()
                    .unwrap_or_else(|| id_owner(s, true));
                o = join(o, so, &what);
            }
            for r in &rules {
                o = join(o, id_owner(r, false), &what);
            }
            push(what, n, o);
        }
    }
    if let Some(Kind::Object(m)) = root
        .get("plugins")
        .and_then(|p| p.get("storage_manager"))
        .and_then(|p| p.get("storages"))
        .map(|n| &n.kind)
    {
        for (name, n) in m {
            let o = match name.strip_prefix("sovereign_from_") {
                Some(s) if valid_sovereign(s) => Owner::Sovereign(s.to_string()),
                Some(_) => Owner::Unclear(name.clone()),
                None => Owner::Nobody,
            };
            push(format!("storage {name}"), n, o);
        }
    }
    Ok(out)
}

/// One hunk of a unified diff, with the lines it changes on each side.
#[derive(Debug, Clone)]
pub struct Hunk {
    pub text: String,
    /// Each line after the `@@` line: its tag (' ', '-', '+'), its text,
    /// its before-side line number (0 for '+') and its after-side line
    /// number (0 for '-').
    pub lines: Vec<(char, String, usize, usize)>,
    /// Before-side line numbers of its `-` lines.
    pub removed: Vec<usize>,
    /// After-side line numbers of its `+` lines.
    pub added: Vec<usize>,
}

/// The hunks of `diff` (a `--- before` / `+++ after` header and its hunks),
/// and the after side: `before` with the hunks applied. Refused when a hunk's
/// context or removed lines are not `before`'s at that place.
pub fn apply(before: &str, diff: &str) -> Result<(String, Vec<Hunk>), String> {
    let at = regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").expect("regex");
    let old: Vec<&str> = before.lines().collect();
    let mut new: Vec<String> = Vec::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut next = 0usize; // index into `old` not yet copied
    let mut lines = diff.lines().peekable();
    while let Some(l) = lines.next() {
        let Some(c) = at.captures(l) else {
            continue;
        };
        let o_start: usize = c[1].parse().unwrap_or(0);
        let o_len: usize = c.get(2).map_or(1, |m| m.as_str().parse().unwrap_or(0));
        let first = if o_len == 0 {
            o_start
        } else {
            o_start.saturating_sub(1)
        };
        if first < next || first > old.len() {
            return Err(format!("a hunk ({l}) does not fit the live configuration"));
        }
        new.extend(old[next..first].iter().map(|s| s.to_string()));
        next = first;
        let mut h = Hunk {
            text: format!("{l}\n"),
            lines: Vec::new(),
            removed: Vec::new(),
            added: Vec::new(),
        };
        while let Some(b) = lines.peek() {
            if b.starts_with("@@") {
                break;
            }
            let b = lines.next().expect("peeked");
            h.text.push_str(b);
            h.text.push('\n');
            let (tag, body) = b.split_at(b.len().min(1));
            match tag {
                " " | "" => {
                    if old.get(next) != Some(&body) {
                        return Err(format!("a context line of a hunk ({l}) is not the live configuration's line {}", next + 1));
                    }
                    new.push(body.to_string());
                    next += 1;
                    h.lines.push((' ', body.to_string(), next, new.len()));
                }
                "-" => {
                    if old.get(next) != Some(&body) {
                        return Err(format!("a removed line of a hunk ({l}) is not the live configuration's line {}", next + 1));
                    }
                    h.removed.push(next + 1);
                    next += 1;
                    h.lines.push(('-', body.to_string(), next, 0));
                }
                "+" => {
                    new.push(body.to_string());
                    h.added.push(new.len());
                    h.lines.push(('+', body.to_string(), 0, new.len()));
                }
                "\\" => {}
                _ => return Err(format!("a hunk ({l}) holds a line that is not a diff line")),
            }
        }
        hunks.push(h);
    }
    new.extend(old[next..].iter().map(|s| s.to_string()));
    let mut after = new.join("\n");
    if !after.is_empty() {
        after.push('\n');
    }
    Ok((after, hunks))
}

/// What the dry run changes, by entry.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    /// This partner's entries: `key\t<state>\t<entry as rendered>` per entry,
    /// sorted; state is added, removed, changed or same.
    pub bound: String,
    /// How many of this partner's entries change.
    pub partner_changed: usize,
    /// The hunks that change a line of this partner's entries.
    pub partner_hunks: Vec<String>,
    /// Every hunk that changes a line outside this partner's entries, with
    /// those lines and the context outside them only.
    pub other_hunks: Vec<String>,
}

impl Changes {
    /// The other hunks without their `@@` line numbers, as shown and checked.
    pub fn other_text(&self) -> String {
        let at = regex::Regex::new(r"^@@ [^@]* @@").expect("regex");
        self.other_hunks
            .iter()
            .flat_map(|h| h.lines().map(|l| format!("{}\n", at.replace(l, "@@"))))
            .collect()
    }
}

/// The dry run read by entry: `before` (the live configuration) and its diff.
/// Refused when an entry of another sovereign (or one named like a
/// sovereign's outside the grammar) differs between the two sides: that is
/// another admission's change, never carried in this one.
pub fn changes(
    before: &str,
    diff: &str,
    them: &str,
    cns: &BTreeMap<String, String>,
) -> Result<Changes, String> {
    let (after, hunks) = apply(before, diff)?;
    let b =
        entries(before, cns).map_err(|e| format!("the live configuration does not parse: {e}"))?;
    let a = entries(&after, cns)
        .map_err(|e| format!("the rendered configuration does not parse: {e}"))?;
    let bm: BTreeMap<&str, &Entry> = b.iter().map(|e| (e.key.as_str(), e)).collect();
    let am: BTreeMap<&str, &Entry> = a.iter().map(|e| (e.key.as_str(), e)).collect();
    let mut keys: Vec<&str> = bm.keys().chain(am.keys()).copied().collect();
    keys.sort();
    keys.dedup();
    let mine = Owner::Sovereign(them.to_string());
    let mut out = Changes::default();
    let mut others: Vec<String> = Vec::new();
    let mut spans_before: Vec<(usize, usize)> = Vec::new();
    let mut spans_after: Vec<(usize, usize)> = Vec::new();
    // Entries that are the same on both sides: a diff can still move one of
    // their lines (a closing brace aligned with a neighbour's), which changes
    // nothing.
    let mut same_before: Vec<(usize, usize)> = Vec::new();
    let mut same_after: Vec<(usize, usize)> = Vec::new();
    for k in keys {
        let (x, y) = (bm.get(k), am.get(k));
        let owners: Vec<&Owner> = x.iter().chain(y.iter()).map(|e| &e.owner).collect();
        let differs = x.map(|e| &e.canon) != y.map(|e| &e.canon);
        if owners.contains(&&mine) {
            if owners.iter().any(|o| **o != mine) {
                return Err(format!(
                    "{k} is this partner's on one side of the dry run and not on the other"
                ));
            }
            let state = match (x, y) {
                (None, Some(_)) => "added",
                (Some(_), None) => "removed",
                _ if differs => "changed",
                _ => "same",
            };
            if state != "same" {
                out.partner_changed += 1;
            }
            out.bound.push_str(&format!(
                "{k}\t{state}\t{}\n",
                y.map(|e| e.canon.as_str()).unwrap_or("-")
            ));
            spans_before.extend(x.map(|e| e.lines));
            spans_after.extend(y.map(|e| e.lines));
            continue;
        }
        if !differs {
            same_before.extend(x.map(|e| e.lines));
            same_after.extend(y.map(|e| e.lines));
        }
        if differs {
            for o in owners {
                match o {
                    Owner::Sovereign(s) => others.push(s.clone()),
                    Owner::Unclear(w) => others.push(format!(
                        "{w} (not a sovereign's by the template's id grammar)"
                    )),
                    Owner::Nobody => {}
                }
            }
        }
    }
    others.sort();
    others.dedup();
    if !others.is_empty() {
        return Err(format!(
            "the dry run also changes the rules of {}, which is another admission's change and never carried in this one",
            others.join(", ")
        ));
    }
    let inside = |n: usize, spans: &[(usize, usize)]| spans.iter().any(|(s, e)| *s <= n && n <= *e);
    let mine_line = |(_, _, b, a): &(char, String, usize, usize)| {
        (*b > 0 && inside(*b, &spans_before)) || (*a > 0 && inside(*a, &spans_after))
    };
    let moved = |(_, _, b, a): &(char, String, usize, usize)| {
        (*b > 0 && inside(*b, &same_before)) || (*a > 0 && inside(*a, &same_after))
    };
    for h in hunks {
        if h.lines.iter().any(|l| l.0 != ' ' && mine_line(l)) {
            out.partner_hunks.push(h.text.clone());
        }
        if h.lines
            .iter()
            .any(|l| l.0 != ' ' && !mine_line(l) && !moved(l))
        {
            let mut o = h.text.lines().next().unwrap_or("@@").to_string();
            o.push('\n');
            for l in h.lines.iter().filter(|l| !mine_line(l)) {
                o.push_str(&format!("{}{}\n", l.0, l.1));
            }
            out.other_hunks.push(o);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"// a core
{
  plugins: {
    storage_manager: {
      storages: {
        audit: { key_expr: "ops/**", },
        "sovereign_from_xab": {
          key_expr: "from/xab/**",
          time_to_live: 1000,
        },
      },
    },
  },
  access_control: {
    rules: [
      {
        id: "sovereign-xab-r",
        messages: ["put"],
        flows: ["egress"],
        permission: "allow",
        key_exprs: ["from/xaa/rel-a/**"],
      },
      /* another */ { id: 'operator-w', key_exprs: ["ops/**"], },
    ],
    subjects: [
      { id: "sovereign-xab", cert_common_names: ["fed.xab.xaa.01"] },
      { id: "sovereign-xab-republisher", cert_common_names: ["fed.xaa.xab.republisher.01"] },
      { id: "operator", cert_common_names: ["op"] },
    ],
    policies: [
      { rules: ["sovereign-xab-r"], subjects: ["sovereign-xab"] },
    ],
  },
}
"#;

    fn cns() -> BTreeMap<String, String> {
        [
            ("fed.xab.xaa.01", "xab"),
            ("fed.xaa.xab.republisher.01", "xab"),
            ("fed.xac.xaa.01", "xac"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
    }

    fn diff(before: &str, after: &str) -> String {
        // A one-hunk diff of the whole file, as `--- before` / `+++ after`.
        let (b, a): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
        let mut d = format!(
            "--- before: /c\n+++ after\n@@ -1,{} +1,{} @@\n",
            b.len(),
            a.len()
        );
        for l in &b {
            d.push_str(&format!("-{l}\n"));
        }
        for l in &a {
            d.push_str(&format!("+{l}\n"));
        }
        d
    }

    #[test]
    fn entries_are_read_by_id_with_their_owner_and_lines() {
        let e = entries(CONFIG, &cns()).unwrap();
        let get = |k: &str| e.iter().find(|x| x.key == k).unwrap();
        assert_eq!(
            get("rule sovereign-xab-r").owner,
            Owner::Sovereign("xab".into())
        );
        assert_eq!(get("rule sovereign-xab-r").lines, (16, 22));
        assert_eq!(get("rule operator-w").owner, Owner::Nobody);
        assert_eq!(
            get("subject sovereign-xab-republisher").owner,
            Owner::Sovereign("xab".into())
        );
        assert_eq!(
            get("policy sovereign-xab").owner,
            Owner::Sovereign("xab".into())
        );
        assert_eq!(
            get("storage sovereign_from_xab").owner,
            Owner::Sovereign("xab".into())
        );
        assert_eq!(get("storage audit").owner, Owner::Nobody);
    }

    #[test]
    fn the_id_grammar_is_exact() {
        assert_eq!(
            id_owner("sovereign-xab-w", false),
            Owner::Sovereign("xab".into())
        );
        assert_eq!(
            id_owner("sovereign-xab-rp-w-interest", false),
            Owner::Sovereign("xab".into())
        );
        // An id that merely extends the partner's prefix is another sovereign's.
        assert_eq!(
            id_owner("sovereign-xab-old-w", false),
            Owner::Sovereign("xab-old".into())
        );
        assert_eq!(
            id_owner("sovereign-xab", true),
            Owner::Sovereign("xab".into())
        );
        assert_eq!(
            id_owner("sovereign-Xab", true),
            Owner::Unclear("sovereign-Xab".into())
        );
        assert_eq!(
            id_owner("sovereign-xab-x", false),
            Owner::Unclear("sovereign-xab-x".into())
        );
        assert_eq!(id_owner("operator", true), Owner::Nobody);
        assert!(
            valid_sovereign("xab-two")
                && !valid_sovereign("x")
                && !valid_sovereign("Xab")
                && !valid_sovereign("x.b")
        );
        assert!(valid_cn("fed.xab.xaa.01") && !valid_cn("fed\\.x") && !valid_cn(""));
    }

    /// Every suffix the role's template gives a sovereign's rule or subject id
    /// is in the lists: a new one fails this test until it is added.
    #[test]
    fn the_suffix_lists_hold_every_suffix_the_template_renders() {
        let t = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../ops/ansible/roles/goat-zenoh/templates/config.json5.j2"),
        )
        .unwrap();
        let re = regex::Regex::new(r#"id: "sovereign-\{\{ _p\.sovereign \}\}([^"]*)""#).unwrap();
        let found: Vec<String> = re.captures_iter(&t).map(|c| c[1].to_string()).collect();
        assert!(found.len() >= 10, "{found:?}");
        for s in found {
            assert!(
                s.is_empty()
                    || RULE_SUFFIXES.contains(&s.as_str())
                    || SUBJECT_SUFFIXES.contains(&s.as_str()),
                "the template renders sovereign-<id>{s}, which the lists lack"
            );
        }
    }

    #[test]
    fn a_change_inside_a_partner_entry_is_the_partners_wherever_the_line_is() {
        // ADV1: the release set widened, four lines below the rule's id.
        let after = CONFIG.replace(
            r#"key_exprs: ["from/xaa/rel-a/**"]"#,
            r#"key_exprs: ["**"]"#,
        );
        let c = changes(CONFIG, &diff(CONFIG, &after), "xab", &cns()).unwrap();
        assert_eq!(c.partner_changed, 1);
        assert!(
            c.bound.contains("rule sovereign-xab-r\tchanged\t") && c.bound.contains(r#"["**"]"#),
            "{}",
            c.bound
        );
        // ADV2: the republisher CN changed.
        let after = CONFIG.replace("fed.xaa.xab.republisher.01", "fed.xaa.xab.republisher.02");
        let c = changes(CONFIG, &diff(CONFIG, &after), "xab", &cns()).unwrap();
        assert_eq!(c.partner_changed, 1, "{}", c.bound);
    }

    #[test]
    fn another_sovereigns_change_is_refused_by_name() {
        let with_xac = CONFIG.replace(
            "    policies: [",
            "    policies: [\n      { rules: [\"sovereign-xac-w\"], subjects: [\"sovereign-xac\"] },",
        );
        let widened = with_xac.replace(
            r#"rules: ["sovereign-xac-w"]"#,
            r#"rules: ["sovereign-xac-w", "sovereign-xac-r"]"#,
        );
        let e = changes(&with_xac, &diff(&with_xac, &widened), "xab", &cns()).unwrap_err();
        assert!(e.contains("xac") && e.contains("another admission"), "{e}");
        // An id extending the partner's prefix is another's, never the partner's.
        let old = CONFIG.replace("id: 'operator-w'", "id: 'sovereign-xab-old-w'");
        let e = changes(CONFIG, &diff(CONFIG, &old), "xab", &cns()).unwrap_err();
        assert!(e.contains("xab-old"), "{e}");
        // ADV3: an uppercase id is nobody's to admit, and refused.
        let up = CONFIG.replace("id: 'operator-w'", "id: 'sovereign-Xac-w'");
        let e = changes(CONFIG, &diff(CONFIG, &up), "xab", &cns()).unwrap_err();
        assert!(e.contains("sovereign-Xac-w"), "{e}");
        // ADV4: a CN written with an escape is the parsed CN: another's.
        let esc = CONFIG.replace(
            r#"cert_common_names: ["op"]"#,
            r#"cert_common_names: ["fed.xac.xaa.01"]"#,
        );
        let e = changes(CONFIG, &diff(CONFIG, &esc), "xab", &cns()).unwrap_err();
        assert!(e.contains("xac"), "{e}");
    }

    #[test]
    fn other_changes_are_kept_apart_and_a_hunk_must_fit() {
        let after = CONFIG.replace(
            r#"cert_common_names: ["op"]"#,
            r#"cert_common_names: ["op2"]"#,
        );
        let line = CONFIG
            .lines()
            .position(|l| l.contains(r#"["op"]"#))
            .unwrap()
            + 1;
        let d = format!(
            "--- before: /c\n+++ after\n@@ -{line},1 +{line},1 @@\n-{}\n+{}\n",
            CONFIG.lines().nth(line - 1).unwrap(),
            after.lines().nth(line - 1).unwrap()
        );
        let c = changes(CONFIG, &d, "xab", &cns()).unwrap();
        assert_eq!(
            (
                c.partner_changed,
                c.partner_hunks.len(),
                c.other_hunks.len()
            ),
            (0, 0, 1)
        );
        assert!(c.other_text().starts_with("@@\n"), "{}", c.other_text());
        assert!(
            c.bound.contains("rule sovereign-xab-r\tsame\t"),
            "{}",
            c.bound
        );
        let bad = d.replace(
            &format!("-{}", CONFIG.lines().nth(line - 1).unwrap()),
            "-not this line",
        );
        assert!(apply(CONFIG, &bad).is_err());
    }
}
