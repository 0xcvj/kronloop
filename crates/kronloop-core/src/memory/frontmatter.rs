//! Strict frontmatter parse / render (spec §4.3).
//!
//! Only flat `key: value` lines: scalars, `null`, `true` / `false`, ISO
//! dates, RFC 3339 timestamps and inline lists `[a, b]`. A ` #` comment
//! after a value is dropped. A leading BOM and CRLF line ends are accepted
//! and normalised to LF. Unknown keys are kept verbatim and rendered last.
//! Anything else is `ParseError::BadLine`. No YAML crate.

use super::limits::MAX_FILE_BYTES;
use super::{Author, Importance, Kind, Rank, Status, Trust};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};

/// Every field of spec §4.3, plus `applies_to` (skills, §4.5) and
/// `covered_until` (digests). Absent fields are `None`, empty lists or
/// `false`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontmatter {
    pub id: Option<String>,
    pub kind: Option<Kind>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: Option<Status>,
    pub aliases: Vec<String>,
    pub importance: Option<Importance>,
    pub pinned: bool,
    pub valid_from: Option<NaiveDate>,
    pub valid_until: Option<NaiveDate>,
    pub recorded_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    pub supersedes: Option<String>,
    pub superseded_by: Option<String>,
    pub author: Option<Author>,
    pub rank: Option<Rank>,
    pub source_trust: Option<Trust>,
    pub suspect: Vec<String>,
    pub sources: Vec<String>,
    pub r#override: bool,
    pub conflict: bool,
    pub applies_to: Vec<String>,
    /// Epoch milliseconds.
    pub covered_until: Option<i64>,
    /// Unknown keys in file order: (key, raw value text after `key:`).
    pub extra: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("no frontmatter")]
    NoFrontmatter,
    #[error("frontmatter is not closed with ---")]
    Unterminated,
    #[error("bad frontmatter line {line}")]
    BadLine { line: usize },
    #[error("unknown kind")]
    UnknownKind,
    #[error("file too large")]
    TooLarge,
}

/// Parses a knowledge file into its frontmatter and body.
///
/// Line numbers in `BadLine` are 1-based and count the opening `---` as
/// line 1 (after a BOM is stripped).
pub fn parse(text: &str) -> Result<(Frontmatter, String), ParseError> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(ParseError::TooLarge);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = text.replace("\r\n", "\n");
    let mut lines = text.split_inclusive('\n');
    match lines.next() {
        Some(first) if first.trim_end_matches('\n') == "---" => {}
        _ => return Err(ParseError::NoFrontmatter),
    }
    let mut fm = Frontmatter::default();
    let mut seen: Vec<String> = Vec::new();
    let mut consumed = 4; // "---\n"
    let mut closed = false;
    for (idx, raw) in lines.enumerate() {
        let line_no = idx + 2;
        consumed += raw.len();
        let line = raw.trim_end_matches('\n');
        if line == "---" {
            closed = true;
            break;
        }
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = ParseError::BadLine { line: line_no };
        let (key, raw_value) = line.split_once(':').ok_or(bad.clone())?;
        if !is_key(key) {
            return Err(bad);
        }
        if seen.iter().any(|k| k == key) {
            return Err(bad);
        }
        seen.push(key.to_string());
        if !raw_value.is_empty() && !raw_value.starts_with(' ') && !raw_value.starts_with('\t') {
            return Err(bad);
        }
        let raw_value = raw_value.trim();
        if !is_known(key) {
            fm.extra.push((key.to_string(), raw_value.to_string()));
            continue;
        }
        let value = parse_value(raw_value).ok_or(bad.clone())?;
        apply(&mut fm, key, value).map_err(|e| e.unwrap_or(bad))?;
    }
    if !closed {
        return Err(ParseError::Unterminated);
    }
    let body = text
        .get(consumed.min(text.len())..)
        .unwrap_or("")
        .to_string();
    Ok((fm, body))
}

/// Renders frontmatter in the spec §4.3 key order, unknown keys last, LF
/// line ends, followed by `body`. Absent values (`None`, empty lists,
/// `false`) are left out.
pub fn render(fm: &Frontmatter, body: &str) -> String {
    let mut out = String::from("---\n");
    let mut put = |key: &str, value: String| {
        out.push_str(key);
        out.push_str(": ");
        out.push_str(&value);
        out.push('\n');
    };
    let s = |v: &Option<String>| v.as_deref().map(quote);
    let list = |v: &[String]| (!v.is_empty()).then(|| render_list(v));
    let flag = |b: bool| b.then(|| "true".to_string());
    let date = |d: &Option<NaiveDate>| d.map(|d| d.format("%Y-%m-%d").to_string());
    let ts = |t: &Option<DateTime<Utc>>| t.map(|t| t.to_rfc3339_opts(SecondsFormat::AutoSi, true));
    let fields: [(&str, Option<String>); 23] = [
        ("id", s(&fm.id)),
        ("kind", fm.kind.map(|k| k.as_str().to_string())),
        ("title", s(&fm.title)),
        ("summary", s(&fm.summary)),
        ("status", fm.status.map(|v| v.as_str().to_string())),
        ("aliases", list(&fm.aliases)),
        ("importance", fm.importance.map(|v| v.as_str().to_string())),
        ("pinned", flag(fm.pinned)),
        ("valid_from", date(&fm.valid_from)),
        ("valid_until", date(&fm.valid_until)),
        ("recorded_at", ts(&fm.recorded_at)),
        ("updated_at", ts(&fm.updated_at)),
        ("supersedes", s(&fm.supersedes)),
        ("superseded_by", s(&fm.superseded_by)),
        ("author", fm.author.map(|v| v.as_str().to_string())),
        ("rank", fm.rank.map(|v| v.as_str().to_string())),
        (
            "source_trust",
            fm.source_trust.map(|v| v.as_str().to_string()),
        ),
        ("suspect", list(&fm.suspect)),
        ("sources", list(&fm.sources)),
        ("override", flag(fm.r#override)),
        ("conflict", flag(fm.conflict)),
        ("applies_to", list(&fm.applies_to)),
        ("covered_until", fm.covered_until.map(|v| v.to_string())),
    ];
    for (key, value) in fields {
        if let Some(value) = value {
            put(key, value);
        }
    }
    for (key, value) in &fm.extra {
        put(key, value.clone());
    }
    out.push_str("---\n");
    out.push_str(body);
    out
}

/// The copy handed to a run: frontmatter trimmed to `id`, `title`,
/// `status`, `valid_from` and `valid_until`, then the body.
pub fn loaded_copy(fm: &Frontmatter, body: &str) -> String {
    let trimmed = Frontmatter {
        id: fm.id.clone(),
        title: fm.title.clone(),
        status: fm.status,
        valid_from: fm.valid_from,
        valid_until: fm.valid_until,
        ..Frontmatter::default()
    };
    render(&trimmed, body)
}

const KNOWN: [&str; 23] = [
    "id",
    "kind",
    "title",
    "summary",
    "status",
    "aliases",
    "importance",
    "pinned",
    "valid_from",
    "valid_until",
    "recorded_at",
    "updated_at",
    "supersedes",
    "superseded_by",
    "author",
    "rank",
    "source_trust",
    "suspect",
    "sources",
    "override",
    "conflict",
    "applies_to",
    "covered_until",
];

fn is_known(key: &str) -> bool {
    KNOWN.contains(&key)
}

fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A parsed value: `None` for `null` / empty, a scalar, or an inline list.
enum Value {
    Null,
    Scalar(String),
    List(Vec<String>),
}

/// Drops a trailing ` #` comment outside quotes and returns the value text.
fn strip_comment(v: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev_space = true;
    for (i, c) in v.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && prev_space => return v[..i].trim_end(),
            None => {}
        }
        prev_space = c == ' ' || c == '\t';
    }
    v
}

fn parse_value(raw: &str) -> Option<Value> {
    let v = strip_comment(raw).trim();
    if v.is_empty() || v == "null" || v == "~" {
        return Some(Value::Null);
    }
    if let Some(inner) = v.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?;
        return parse_list(inner).map(Value::List);
    }
    parse_scalar(v).map(Value::Scalar)
}

fn parse_scalar(v: &str) -> Option<String> {
    let first = v.chars().next()?;
    if first == '"' {
        let inner = v.strip_prefix('"')?.strip_suffix('"')?;
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    _ => return None,
                },
                '"' => return None,
                c => out.push(c),
            }
        }
        return Some(out);
    }
    if first == '\'' {
        let inner = v.strip_prefix('\'')?.strip_suffix('\'')?;
        if inner.replace("''", "").contains('\'') {
            return None;
        }
        return Some(inner.replace("''", "'"));
    }
    // Plain scalars may not open a YAML structure.
    if matches!(
        first,
        '[' | ']' | '{' | '}' | '|' | '>' | '&' | '*' | '!' | '@' | '`'
    ) || v.starts_with("- ")
        || v == "-"
    {
        return None;
    }
    Some(v.to_string())
}

fn parse_list(inner: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                cur.push(c);
            }
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c == ',' => items.push(std::mem::take(&mut cur)),
            None if matches!(c, '[' | ']' | '{' | '}') => return None,
            None => cur.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    items.push(cur);
    if items.len() == 1 && items[0].trim().is_empty() {
        return Some(Vec::new());
    }
    items
        .into_iter()
        .map(|item| {
            let item = item.trim();
            if item.is_empty() {
                None
            } else {
                parse_scalar(item)
            }
        })
        .collect()
}

/// Err(None) = bad line; Err(Some(e)) = a specific error.
fn apply(fm: &mut Frontmatter, key: &str, value: Value) -> Result<(), Option<ParseError>> {
    fn opt_string(v: Value) -> Result<Option<String>, Option<ParseError>> {
        match v {
            Value::Null => Ok(None),
            Value::Scalar(s) => Ok(Some(s)),
            Value::List(_) => Err(None),
        }
    }
    fn list(v: Value) -> Result<Vec<String>, Option<ParseError>> {
        match v {
            Value::Null => Ok(Vec::new()),
            Value::List(items) => Ok(items),
            Value::Scalar(_) => Err(None),
        }
    }
    fn boolean(v: Value) -> Result<bool, Option<ParseError>> {
        match v {
            Value::Null => Ok(false),
            Value::Scalar(s) if s == "true" => Ok(true),
            Value::Scalar(s) if s == "false" => Ok(false),
            _ => Err(None),
        }
    }
    fn enum_of<T>(v: Value, f: fn(&str) -> Option<T>) -> Result<Option<T>, Option<ParseError>> {
        match opt_string(v)? {
            None => Ok(None),
            Some(s) => f(&s).map(Some).ok_or(None),
        }
    }
    fn date(v: Value) -> Result<Option<NaiveDate>, Option<ParseError>> {
        match opt_string(v)? {
            None => Ok(None),
            Some(s) if s.len() == 10 => NaiveDate::parse_from_str(&s, "%Y-%m-%d")
                .map(Some)
                .map_err(|_| None),
            Some(_) => Err(None),
        }
    }
    fn timestamp(v: Value) -> Result<Option<DateTime<Utc>>, Option<ParseError>> {
        match opt_string(v)? {
            None => Ok(None),
            Some(s) => DateTime::parse_from_rfc3339(&s)
                .map(|t| Some(t.with_timezone(&Utc)))
                .map_err(|_| None),
        }
    }
    match key {
        "id" => fm.id = opt_string(value)?,
        "kind" => {
            fm.kind = match opt_string(value)? {
                None => None,
                Some(s) => Some(Kind::parse(&s).ok_or(Some(ParseError::UnknownKind))?),
            }
        }
        "title" => fm.title = opt_string(value)?,
        "summary" => fm.summary = opt_string(value)?,
        "status" => fm.status = enum_of(value, Status::parse)?,
        "aliases" => fm.aliases = list(value)?,
        "importance" => fm.importance = enum_of(value, Importance::parse)?,
        "pinned" => fm.pinned = boolean(value)?,
        "valid_from" => fm.valid_from = date(value)?,
        "valid_until" => fm.valid_until = date(value)?,
        "recorded_at" => fm.recorded_at = timestamp(value)?,
        "updated_at" => fm.updated_at = timestamp(value)?,
        "supersedes" => fm.supersedes = opt_string(value)?,
        "superseded_by" => fm.superseded_by = opt_string(value)?,
        "author" => fm.author = enum_of(value, Author::parse)?,
        "rank" => fm.rank = enum_of(value, Rank::parse)?,
        "source_trust" => fm.source_trust = enum_of(value, Trust::parse)?,
        "suspect" => fm.suspect = list(value)?,
        "sources" => fm.sources = list(value)?,
        "override" => fm.r#override = boolean(value)?,
        "conflict" => fm.conflict = boolean(value)?,
        "applies_to" => fm.applies_to = list(value)?,
        "covered_until" => {
            fm.covered_until = match opt_string(value)? {
                None => None,
                Some(s) => Some(s.parse::<i64>().map_err(|_| None)?),
            }
        }
        _ => return Err(None),
    }
    Ok(())
}

/// Quotes a scalar when reading it back plain would change it.
fn quote(s: &str) -> String {
    let needs = s.is_empty()
        || s != s.trim()
        || matches!(s, "null" | "~" | "true" | "false")
        || s.contains(" #")
        || s.contains('\t')
        || s.contains('\n')
        || s.contains(',')
        || s.starts_with(['"', '\'', '#'])
        || parse_scalar(s).as_deref() != Some(s);
    if needs {
        let escaped = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t");
        format!("\"{escaped}\"")
    } else {
        s.to_string()
    }
}

fn render_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|i| quote(i)).collect();
    format!("[{}]", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn full() -> Frontmatter {
        Frontmatter {
            id: Some("dec-telegram-first-3c1a".into()),
            kind: Some(Kind::Decision),
            title: Some("Telegram is the first chat channel".into()),
            summary: Some("Telegram before desktop chat; desktop chat deferred.".into()),
            status: Some(Status::Active),
            aliases: vec!["telegram-gateway".into(), "chat kanaal".into()],
            importance: Some(Importance::High),
            pinned: true,
            valid_from: Some(NaiveDate::from_ymd_opt(2026, 11, 17).unwrap()),
            valid_until: Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()),
            recorded_at: Some(Utc.with_ymd_and_hms(2026, 11, 17, 21, 4, 0).unwrap()),
            updated_at: Some(Utc.with_ymd_and_hms(2026, 11, 19, 21, 2, 11).unwrap()),
            supersedes: Some("dec-inapp-chat-only-91bb".into()),
            superseded_by: Some("dec-later-0001".into()),
            author: Some(Author::OtherBot),
            rank: Some(Rank::Owner),
            source_trust: Some(Trust::Exposed),
            suspect: vec!["G3".into(), "G7".into()],
            sources: vec!["msg:0198abc".into(), "run:0198def".into()],
            r#override: true,
            conflict: true,
            applies_to: vec!["prj-kronloop-7f3a".into(), "job:daily-notes".into()],
            covered_until: Some(1_763_600_000_000),
            extra: vec![("custom_key".into(), "anything: goes # here".into())],
        }
    }

    #[test]
    fn frontmatter_roundtrip_all_fields() {
        let fm = full();
        let body = "## Decision\nTelegram first.\n\n## Why\nIt is where Jace is.\n";
        let text = render(&fm, body);
        let (back, back_body) = parse(&text).unwrap();
        assert_eq!(back, fm);
        assert_eq!(back_body, body);
        // Rendering is stable: render(parse(render(x))) == render(x).
        assert_eq!(render(&back, &back_body), text);
        // Key order is the spec §4.3 order, then the extras.
        let keys: Vec<&str> = text
            .lines()
            .skip(1)
            .take_while(|l| *l != "---")
            .map(|l| l.split_once(':').unwrap().0)
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "kind",
                "title",
                "summary",
                "status",
                "aliases",
                "importance",
                "pinned",
                "valid_from",
                "valid_until",
                "recorded_at",
                "updated_at",
                "supersedes",
                "superseded_by",
                "author",
                "rank",
                "source_trust",
                "suspect",
                "sources",
                "override",
                "conflict",
                "applies_to",
                "covered_until",
                "custom_key",
            ]
        );
        assert!(text.contains("\ncustom_key: anything: goes # here\n"));
    }

    #[test]
    fn frontmatter_parses_spec_example() {
        let text = "---\n\
id: dec-telegram-first-3c1a        # Kronloop. Never changes.\n\
kind: decision                     # project | decision | fact | person | skill\n\
title: Telegram is the first chat channel\n\
summary: Telegram before desktop chat; desktop chat deferred.   # <= 80 chars\n\
status: active\n\
aliases: [telegram-gateway]\n\
importance: normal\n\
pinned: false\n\
valid_from: 2026-11-17\n\
valid_until: null\n\
recorded_at: 2026-11-17T21:04:00Z\n\
updated_at: 2026-11-19T21:02:11Z\n\
supersedes: dec-inapp-chat-only-91bb\n\
superseded_by: null\n\
author: bot\n\
rank: owner\n\
source_trust: clean\n\
suspect: []\n\
sources: [msg:0198, run:0198]\n\
override: false\n\
conflict: false\n\
---\n\
body\n";
        let (fm, body) = parse(text).unwrap();
        assert_eq!(fm.id.as_deref(), Some("dec-telegram-first-3c1a"));
        assert_eq!(fm.kind, Some(Kind::Decision));
        assert_eq!(
            fm.summary.as_deref(),
            Some("Telegram before desktop chat; desktop chat deferred.")
        );
        assert_eq!(fm.importance, Some(Importance::Normal));
        assert!(!fm.pinned);
        assert_eq!(fm.valid_until, None);
        assert_eq!(fm.superseded_by, None);
        assert_eq!(fm.sources, vec!["msg:0198", "run:0198"]);
        assert!(fm.suspect.is_empty());
        assert_eq!(fm.rank, Some(Rank::Owner));
        assert_eq!(fm.source_trust, Some(Trust::Clean));
        assert_eq!(body, "body\n");
    }

    #[test]
    fn frontmatter_bom_crlf_accepted() {
        let text = "\u{feff}---\r\nid: prj-kronloop-7f3a\r\nkind: project\r\ntitle: Kronloop\r\n---\r\n## State\r\nShipping.\r\n";
        let (fm, body) = parse(text).unwrap();
        assert_eq!(fm.id.as_deref(), Some("prj-kronloop-7f3a"));
        assert_eq!(fm.kind, Some(Kind::Project));
        assert_eq!(fm.title.as_deref(), Some("Kronloop"));
        assert_eq!(body, "## State\nShipping.\n");
        // The next Kronloop write is LF only, without a BOM.
        let out = render(&fm, &body);
        assert!(!out.contains('\r'));
        assert!(!out.starts_with('\u{feff}'));
        assert!(out.starts_with("---\nid: prj-kronloop-7f3a\n"));
    }

    #[test]
    fn nested_yaml_is_bad_line() {
        let cases = [
            // An indented continuation (nested map / block list).
            ("---\nid: x\naliases:\n  - a\n---\n", 4),
            ("---\nmeta:\n  key: value\n---\n", 3),
            // A block list item at the top level.
            ("---\n- a\n---\n", 2),
            // A flow map.
            ("---\ntitle: x\nsources: {a: 1}\n---\n", 3),
            // A nested inline list.
            ("---\naliases: [a, [b, c]]\n---\n", 2),
            // A multi-line scalar marker.
            ("---\nsummary: |\n  text\n---\n", 2),
            // A line without a key.
            ("---\nid: x\njust words\n---\n", 3),
            // A bad value for a known key.
            ("---\nstatus: maybe\n---\n", 2),
            ("---\npinned: yes\n---\n", 2),
            ("---\nvalid_from: 17-11-2026\n---\n", 2),
            // A duplicate key.
            ("---\nid: a\nid: b\n---\n", 3),
        ];
        for (text, line) in cases {
            assert_eq!(
                parse(text).unwrap_err(),
                ParseError::BadLine { line },
                "{text:?}"
            );
        }
    }

    #[test]
    fn other_parse_errors() {
        assert_eq!(parse("# Title\n").unwrap_err(), ParseError::NoFrontmatter);
        assert_eq!(parse("").unwrap_err(), ParseError::NoFrontmatter);
        assert_eq!(
            parse("---\nid: x\nno end\n").unwrap_err(),
            ParseError::BadLine { line: 3 }
        );
        assert_eq!(parse("---\nid: x\n").unwrap_err(), ParseError::Unterminated);
        assert_eq!(
            parse("---\nkind: diary\n---\n").unwrap_err(),
            ParseError::UnknownKind
        );
        let big = format!("---\nid: x\n---\n{}", "a".repeat(MAX_FILE_BYTES as usize));
        assert_eq!(parse(&big).unwrap_err(), ParseError::TooLarge);
    }

    #[test]
    fn quoted_scalars_and_comments() {
        let text = "---\ntitle: \"C# tips: the # sign\"   # comment\nsummary: 'it''s fine'\naliases: [\"a, b\", c]\n---\n";
        let (fm, _) = parse(text).unwrap();
        assert_eq!(fm.title.as_deref(), Some("C# tips: the # sign"));
        assert_eq!(fm.summary.as_deref(), Some("it's fine"));
        assert_eq!(fm.aliases, vec!["a, b", "c"]);
        let (again, _) = parse(&render(&fm, "")).unwrap();
        assert_eq!(again, fm);
    }

    #[test]
    fn loaded_copy_strips_kronloop_fields() {
        let fm = full();
        let out = loaded_copy(&fm, "## Decision\nTelegram first.\n");
        assert_eq!(
            out,
            "---\nid: dec-telegram-first-3c1a\ntitle: Telegram is the first chat channel\nstatus: active\nvalid_from: 2026-11-17\nvalid_until: 2026-12-01\n---\n## Decision\nTelegram first.\n"
        );
        for key in [
            "recorded_at",
            "source_trust",
            "sources",
            "suspect",
            "rank",
            "author",
            "custom_key",
        ] {
            assert!(!out.contains(&format!("{key}:")), "{key} leaked");
        }
    }
}
