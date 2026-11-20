//! Ids, paths, body shapes and fact lines (spec §4.1, §4.3).

use super::frontmatter::ParseError;
use super::{is_kronloop_owned, Kind, Rank};
use chrono::NaiveDate;

/// `<kind prefix>-<first slug>-<4 hex>`, e.g. `dec-telegram-first-3c1a`.
pub fn mint_id(kind: Kind, first_slug: &str, hex4: &str) -> String {
    todo!("{kind:?}{first_slug}{hex4}")
}

/// The kind of a knowledge file from its path relative to `memory/`.
pub fn kind_of_path(rel: &str) -> Option<Kind> {
    todo!("{rel}")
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

pub fn parse_fact_line(line: &str) -> Result<FactLine, ParseError> {
    todo!("{line}")
}

pub fn render_fact_line(f: &FactLine) -> String {
    todo!("{f:?}")
}

pub fn headings(kind: Kind) -> &'static [&'static str] {
    todo!("{kind:?}")
}

pub fn split_sections(body: &str) -> Vec<(String, String)> {
    todo!("{body}")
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
        assert_eq!(mint_id(Kind::Skill, "release-notes", "1234"), "skl-release-notes-1234");
        // Slugs are normalised: lower case, one dash between words.
        assert_eq!(
            mint_id(Kind::Decision, "  Telegram First!  ", "3C1A"),
            "dec-telegram-first-3c1a"
        );
        assert_eq!(mint_id(Kind::Project, "Über café", "0001"), "prj-ber-caf-0001");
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
        assert_eq!(parse_fact_line(&render_fact_line(&assigned)).unwrap(), assigned);

        // A bare line and a line whose text starts with a parenthesis.
        let bare = parse_fact_line("- (beta) export works").unwrap();
        assert_eq!(bare.text, "(beta) export works");
        assert_eq!(bare.id, None);
        assert_eq!(render_fact_line(&bare), "- (beta) export works");
        // CRLF tail is tolerated.
        assert_eq!(parse_fact_line("- x (since 2026-01-02)\r").unwrap().since, Some(d("2026-01-02")));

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
        assert_eq!(headings(Kind::Decision), ["Decision", "Why", "Rejected alternatives"]);
        assert_eq!(headings(Kind::Person), ["Who", "Preferences", "Last contact"]);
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
                ("State".to_string(), "Shipping.\n### detail\nmore\n".to_string()),
                ("Next".to_string(), "```\n## not a heading\n```\n".to_string()),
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
