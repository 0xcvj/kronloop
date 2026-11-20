//! Ids, paths, body shapes and fact lines (spec §4.1, §4.3).

use super::frontmatter::ParseError;
use super::{is_kronloop_owned, Kind, Rank};
use chrono::NaiveDate;

/// `<kind prefix>-<first slug>-<4 hex>`, e.g. `dec-telegram-first-3c1a`.
///
/// The slug is normalised (ASCII letters and digits, lower case, one `-`
/// between words); `hex4` is lower-cased.
pub fn mint_id(kind: Kind, first_slug: &str, hex4: &str) -> String {
    format!(
        "{}-{}-{}",
        kind.prefix(),
        slugify(first_slug),
        hex4.to_ascii_lowercase()
    )
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let folded = fold_diacritic(c);
        if !folded.is_empty() {
            out.push_str(folded);
        } else if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Common Latin letters with diacritics, folded to their lower-case base
/// letter(s). `""` for anything else.
fn fold_diacritic(c: char) -> &'static str {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => "a",
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => "e",
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => "i",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => "o",
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => "u",
        'ý' | 'ÿ' | 'Ý' => "y",
        'ç' | 'Ç' => "c",
        'ñ' | 'Ñ' => "n",
        'ß' => "ss",
        _ => "",
    }
}

/// The kind of a knowledge file from its path relative to `memory/`.
///
/// `playbook.md`, or `<kind dir>/<name>.md` exactly one level deep.
/// Kronloop-owned paths and anything else return `None`.
pub fn kind_of_path(rel: &str) -> Option<Kind> {
    if is_kronloop_owned(rel) {
        return None;
    }
    if rel == "playbook.md" {
        return Some(Kind::Playbook);
    }
    let (dir, name) = rel.split_once('/')?;
    let stem = name.strip_suffix(".md")?;
    if stem.is_empty() || stem.contains('/') {
        return None;
    }
    Kind::ALL
        .into_iter()
        .find(|k| *k != Kind::Playbook && k.dir() == dir)
}

/// One line of a fact topic: `- (f-2a91 · since 2026-10-02 · owner) text`
/// (Kronloop form) or `- text (since 2026-10-02)` (writer form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactLine {
    pub id: Option<String>,
    pub since: Option<NaiveDate>,
    pub rank: Option<Rank>,
    pub text: String,
}

const META_SEP: &str = " \u{b7} ";
const BAD: ParseError = ParseError::BadLine { line: 1 };

fn parse_date(s: &str) -> Option<NaiveDate> {
    if s.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

fn is_fact_id(s: &str) -> bool {
    s.strip_prefix("f-")
        .is_some_and(|hex| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Parses one fact line. Errors are `BadLine { line: 1 }`; the caller knows
/// the real line number.
///
/// The Kronloop form is recognised when the line opens with `(` and the
/// first part inside is an `f-` id or `since <date>`; every part must then
/// be valid. Any other text is the writer form, with an optional trailing
/// `(since <date>)`.
pub fn parse_fact_line(line: &str) -> Result<FactLine, ParseError> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let rest = line.strip_prefix("- ").ok_or(BAD)?;
    if let Some(inner) = rest.strip_prefix('(') {
        if let Some((meta, text)) = inner.split_once(')') {
            let first = meta.split(META_SEP).next().unwrap_or("");
            if is_fact_id(first) || first.starts_with("since ") {
                let mut f = FactLine {
                    id: None,
                    since: None,
                    rank: None,
                    text: text.trim().to_string(),
                };
                for part in meta.split(META_SEP) {
                    if is_fact_id(part) && f.id.is_none() && f.since.is_none() && f.rank.is_none() {
                        f.id = Some(part.to_string());
                    } else if let Some(date) = part.strip_prefix("since ") {
                        if f.since.is_some() || f.rank.is_some() {
                            return Err(BAD);
                        }
                        f.since = Some(parse_date(date).ok_or(BAD)?);
                    } else if f.rank.is_none() {
                        f.rank = Some(Rank::parse(part).ok_or(BAD)?);
                    } else {
                        return Err(BAD);
                    }
                }
                if f.text.is_empty() {
                    return Err(BAD);
                }
                return Ok(f);
            }
        }
    }
    let rest = rest.trim();
    if rest.is_empty() {
        return Err(BAD);
    }
    if let Some(head) = rest.strip_suffix(')') {
        if let Some((text, date)) = head.rsplit_once(" (since ") {
            if let Some(since) = parse_date(date) {
                if !text.trim().is_empty() {
                    return Ok(FactLine {
                        id: None,
                        since: Some(since),
                        rank: None,
                        text: text.trim().to_string(),
                    });
                }
            }
        }
    }
    Ok(FactLine {
        id: None,
        since: None,
        rank: None,
        text: rest.to_string(),
    })
}

/// Kronloop form once an id or a rank is set; otherwise the writer form.
pub fn render_fact_line(f: &FactLine) -> String {
    if f.id.is_some() || f.rank.is_some() {
        let mut parts: Vec<String> = Vec::new();
        if let Some(id) = &f.id {
            parts.push(id.clone());
        }
        if let Some(since) = f.since {
            parts.push(format!("since {}", since.format("%Y-%m-%d")));
        }
        if let Some(rank) = f.rank {
            parts.push(rank.as_str().to_string());
        }
        format!("- ({}) {}", parts.join(META_SEP), f.text)
    } else if let Some(since) = f.since {
        format!("- {} (since {})", f.text, since.format("%Y-%m-%d"))
    } else {
        format!("- {}", f.text)
    }
}

/// The fixed `## ` headings of a kind's body, without the `## ` (spec §4.3).
/// Fact topics and the playbook are a list only and have none.
pub fn headings(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Project => &["State", "Next", "Constraints", "Open questions"],
        Kind::Decision => &["Decision", "Why", "Rejected alternatives"],
        Kind::Person => &["Who", "Preferences", "Last contact"],
        Kind::Skill => &["When to use", "Steps", "Checks", "Pitfalls"],
        Kind::Fact | Kind::Playbook => &[],
    }
}

/// Splits a body at its `## ` headings. Text before the first heading comes
/// first with heading `""` (only when there is any). Deeper headings stay in
/// their section; lines inside ``` fences never split.
pub fn split_sections(body: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut heading = String::new();
    let mut content = String::new();
    let mut started = false;
    let mut in_fence = false;
    for line in body.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        let new_heading = if in_fence {
            None
        } else {
            bare.strip_prefix("## ")
        };
        if let Some(h) = new_heading {
            if started || !content.is_empty() {
                out.push((std::mem::take(&mut heading), std::mem::take(&mut content)));
            }
            heading = h.trim().to_string();
            started = true;
        } else {
            content.push_str(line);
        }
    }
    if started || !content.is_empty() {
        out.push((heading, content));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn mint_id_format() {
        assert_eq!(
            mint_id(Kind::Decision, "telegram-first", "3c1a"),
            "dec-telegram-first-3c1a"
        );
        assert_eq!(
            mint_id(Kind::Project, "kronloop", "7f3a"),
            "prj-kronloop-7f3a"
        );
        assert_eq!(mint_id(Kind::Fact, "builds", "00ff"), "fct-builds-00ff");
        assert_eq!(mint_id(Kind::Person, "jace", "abcd"), "per-jace-abcd");
        assert_eq!(
            mint_id(Kind::Skill, "release-notes", "1234"),
            "skl-release-notes-1234"
        );
        // Slugs are normalised: lower case, one dash between words.
        assert_eq!(
            mint_id(Kind::Decision, "  Telegram First!  ", "3C1A"),
            "dec-telegram-first-3c1a"
        );
        assert_eq!(
            mint_id(Kind::Project, "Über café", "0001"),
            "prj-uber-cafe-0001"
        );
        // Common diacritics fold to their base letter; other non-ASCII is dropped.
        assert_eq!(
            mint_id(Kind::Project, "één project", "0002"),
            "prj-een-project-0002"
        );
        assert_eq!(mint_id(Kind::Person, "Straße", "0003"), "per-strasse-0003");
        assert_eq!(mint_id(Kind::Fact, "日本 tips", "0004"), "fct-tips-0004");
    }

    #[test]
    fn kind_of_path_cases() {
        assert_eq!(kind_of_path("playbook.md"), Some(Kind::Playbook));
        assert_eq!(kind_of_path("skills/release-notes.md"), Some(Kind::Skill));
        assert_eq!(kind_of_path("projects/kronloop.md"), Some(Kind::Project));
        assert_eq!(kind_of_path("decisions/telegram.md"), Some(Kind::Decision));
        assert_eq!(kind_of_path("facts/builds.md"), Some(Kind::Fact));
        assert_eq!(kind_of_path("people/jace.md"), Some(Kind::Person));
        assert_eq!(kind_of_path("index.md"), None);
        assert_eq!(kind_of_path("digests/day/2026-11-19.md"), None);
        assert_eq!(kind_of_path("archive/2026-11/projects/x.md"), None);
        assert_eq!(kind_of_path("legacy/MEMORY.md"), None);
        assert_eq!(kind_of_path("projects/sub/x.md"), None);
        assert_eq!(kind_of_path("projects/x.txt"), None);
        assert_eq!(kind_of_path("projects/.md"), None);
        assert_eq!(kind_of_path("MEMORY.md"), None);
    }

    #[test]
    fn fact_line_both_forms() {
        let kron = "- (f-2a91 · since 2026-10-02 · owner) Release builds are signed on macOS only.";
        let f = parse_fact_line(kron).unwrap();
        assert_eq!(
            f,
            FactLine {
                id: Some("f-2a91".into()),
                since: Some(d("2026-10-02")),
                rank: Some(Rank::Owner),
                text: "Release builds are signed on macOS only.".into(),
            }
        );
        assert_eq!(render_fact_line(&f), kron);

        let writer = "- Release builds are signed on macOS only. (since 2026-10-02)";
        let w = parse_fact_line(writer).unwrap();
        assert_eq!(
            w,
            FactLine {
                id: None,
                since: Some(d("2026-10-02")),
                rank: None,
                text: "Release builds are signed on macOS only.".into(),
            }
        );
        assert_eq!(render_fact_line(&w), writer);

        // Once Kronloop assigns id and rank, the line takes the Kronloop form.
        let assigned = FactLine {
            id: Some("f-0001".into()),
            rank: Some(Rank::OtherBot),
            ..w
        };
        assert_eq!(
            render_fact_line(&assigned),
            "- (f-0001 · since 2026-10-02 · other_bot) Release builds are signed on macOS only."
        );
        assert_eq!(
            parse_fact_line(&render_fact_line(&assigned)).unwrap(),
            assigned
        );

        // A bare line and a line whose text starts with a parenthesis.
        let bare = parse_fact_line("- (beta) export works").unwrap();
        assert_eq!(bare.text, "(beta) export works");
        assert_eq!(bare.id, None);
        assert_eq!(render_fact_line(&bare), "- (beta) export works");
        // CRLF tail is tolerated.
        assert_eq!(
            parse_fact_line("- x (since 2026-01-02)\r").unwrap().since,
            Some(d("2026-01-02"))
        );

        // Not a list line, or a broken meta part.
        assert_eq!(
            parse_fact_line("Release builds").unwrap_err(),
            ParseError::BadLine { line: 1 }
        );
        assert_eq!(
            parse_fact_line("- (f-2a91 · since yesterday · owner) x").unwrap_err(),
            ParseError::BadLine { line: 1 }
        );
        assert_eq!(
            parse_fact_line("- (f-2a91 · since 2026-10-02 · boss) x").unwrap_err(),
            ParseError::BadLine { line: 1 }
        );
        assert_eq!(
            parse_fact_line("- (f-2a91) ").unwrap_err(),
            ParseError::BadLine { line: 1 }
        );
    }

    #[test]
    fn headings_per_kind() {
        assert_eq!(
            headings(Kind::Project),
            ["State", "Next", "Constraints", "Open questions"]
        );
        assert_eq!(
            headings(Kind::Decision),
            ["Decision", "Why", "Rejected alternatives"]
        );
        assert_eq!(
            headings(Kind::Person),
            ["Who", "Preferences", "Last contact"]
        );
        assert_eq!(
            headings(Kind::Skill),
            ["When to use", "Steps", "Checks", "Pitfalls"]
        );
        assert!(headings(Kind::Fact).is_empty());
        assert!(headings(Kind::Playbook).is_empty());
    }

    #[test]
    fn split_sections_cases() {
        let body = "intro line\n## State\nShipping.\n### detail\nmore\n## Next\n```\n## not a heading\n```\n";
        assert_eq!(
            split_sections(body),
            vec![
                ("".to_string(), "intro line\n".to_string()),
                (
                    "State".to_string(),
                    "Shipping.\n### detail\nmore\n".to_string()
                ),
                (
                    "Next".to_string(),
                    "```\n## not a heading\n```\n".to_string()
                ),
            ]
        );
        assert_eq!(
            split_sections("## Who\nJace\n"),
            vec![("Who".to_string(), "Jace\n".to_string())]
        );
        assert_eq!(
            split_sections("- a fact\n- another\n"),
            vec![("".to_string(), "- a fact\n- another\n".to_string())]
        );
        assert!(split_sections("").is_empty());
    }
}
