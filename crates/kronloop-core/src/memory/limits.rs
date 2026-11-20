//! Per-file limits of spec §4.2. Every number here comes from that table.

use super::Kind;

/// A size limit in characters, with optional line limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub chars: usize,
    pub lines: Option<usize>,
    pub per_line: Option<usize>,
}

const fn chars(n: usize) -> Limit {
    Limit {
        chars: n,
        lines: None,
        per_line: None,
    }
}

/// The limit for one knowledge file of `kind`.
pub fn limit(kind: Kind) -> Limit {
    match kind {
        Kind::Playbook => chars(2_000),
        Kind::Skill => chars(2_500),
        Kind::Project => chars(3_000),
        Kind::Decision => chars(1_500),
        Kind::Fact => Limit {
            chars: 2_000,
            lines: Some(20),
            per_line: Some(200),
        },
        Kind::Person => chars(1_500),
    }
}

/// `agent.md`: warn above this; never cut.
pub const AGENT_WARN_CHARS: usize = 6_000;
/// `owner/profile.md`.
pub const OWNER_PROFILE_CHARS: usize = 1_500;
/// `index.md` (generated).
pub const INDEX: Limit = Limit {
    chars: 4_000,
    lines: Some(40),
    per_line: Some(100),
};
/// `digests/day/*.md`.
pub const DIGEST_DAY: usize = 600;
/// `digests/week/*.md`.
pub const DIGEST_WEEK: usize = 1_200;
/// `digests/month/*.md`.
pub const DIGEST_MONTH: usize = 2_000;
/// One note (row).
pub const NOTE_CHARS: usize = 500;
/// Notes per run; extra ones are stored as `overflow`.
pub const NOTES_PER_RUN: usize = 30;
/// Newest notes loaded into a run, in characters.
pub const NOTES_LOADED_CHARS: usize = 1_200;
/// One intention (row, spec §10).
pub const INTENTION_CHARS: usize = 300;

/// Files larger than this are flagged and not read.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row of spec §4.2, in table order.
    #[test]
    fn limits_match_spec() {
        // (row, actual, expected)
        let rows: Vec<(&str, Limit, Limit)> = vec![
            ("agent.md (warn)", chars(AGENT_WARN_CHARS), chars(6_000)),
            ("owner/profile.md", chars(OWNER_PROFILE_CHARS), chars(1_500)),
            ("playbook.md", limit(Kind::Playbook), chars(2_000)),
            ("skills/*.md", limit(Kind::Skill), chars(2_500)),
            ("projects/*.md", limit(Kind::Project), chars(3_000)),
            ("decisions/*.md", limit(Kind::Decision), chars(1_500)),
            (
                "facts/*.md",
                limit(Kind::Fact),
                Limit {
                    chars: 2_000,
                    lines: Some(20),
                    per_line: Some(200),
                },
            ),
            ("people/*.md", limit(Kind::Person), chars(1_500)),
            (
                "index.md",
                INDEX,
                Limit {
                    chars: 4_000,
                    lines: Some(40),
                    per_line: Some(100),
                },
            ),
            ("digests/day/*.md", chars(DIGEST_DAY), chars(600)),
            ("digests/week/*.md", chars(DIGEST_WEEK), chars(1_200)),
            ("digests/month/*.md", chars(DIGEST_MONTH), chars(2_000)),
            ("note (each)", chars(NOTE_CHARS), chars(500)),
            ("note (per run)", chars(NOTES_PER_RUN), chars(30)),
            ("note (loaded)", chars(NOTES_LOADED_CHARS), chars(1_200)),
            ("intention (each)", chars(INTENTION_CHARS), chars(300)),
        ];
        for (row, actual, expected) in rows {
            assert_eq!(actual, expected, "§4.2 row {row}");
        }
        // archive/** has no limit (disk only): it has no Kind and no constant.
        assert_eq!(MAX_FILE_BYTES, 262_144);
    }
}
