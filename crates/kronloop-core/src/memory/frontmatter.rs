//! Strict frontmatter parse / render (spec §4.3).
//!
//! Only flat `key: value` lines: scalars, `null`, `true` / `false`, ISO
//! dates, RFC 3339 timestamps and inline lists `[a, b]`. A ` #` comment
//! after a value is dropped. A leading BOM and CRLF line ends are accepted
//! and normalised to LF. Unknown keys are kept verbatim and rendered last.
//! Anything else is `ParseError::BadLine`. No YAML crate.

use super::limits::MAX_FILE_BYTES;
use super::{Author, Importance, Kind, Rank, Status, Trust};
use chrono::{DateTime, NaiveDate, Utc};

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

pub fn parse(text: &str) -> Result<(Frontmatter, String), ParseError> {
    todo!("{text}")
}

pub fn render(fm: &Frontmatter, body: &str) -> String {
    todo!("{fm:?}{body}")
}

pub fn loaded_copy(fm: &Frontmatter, body: &str) -> String {
    todo!("{fm:?}{body}")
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
