//! Fact reconciliation (spec §7.4): the `RECONCILE.md` file sleep's model
//! fills in, and the parser for its decisions. Rust writes one block per
//! candidate; the model replaces the `decide:` choice list with one choice.
//! Applying a decision happens in the checks (`checks.rs`), never here.

use super::ReconcileCandidate;
use serde::{Deserialize, Serialize};

/// One reconcile decision for a candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    /// New information: the candidate line stays (or is filed).
    Add,
    /// Same fact, better wording: the fact line with this id is rewritten
    /// with the candidate's text, id kept; the candidate line is removed.
    Update(String),
    /// The fact with this id stopped being true: it is retired (never
    /// deleted) with `valid_until` and `replaced by`; the new line stays.
    Supersede(String),
    /// Already known: the duplicate candidate line is removed.
    Noop,
}

/// Why a candidate's `decide:` line gave no decision. An undecided
/// candidate stays as it is and comes back the next night.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum ParseError {
    /// The choice list was left as written, or the line is empty.
    #[error("no decision")]
    Undecided,
    /// No `decide:` line under the candidate.
    #[error("no decide line")]
    MissingDecideLine,
    /// `UPDATE` or `SUPERSEDE` without an `f-…` id.
    #[error("decision needs a fact id")]
    MissingId,
    /// Anything else.
    #[error("unknown decision `{0}`")]
    Unknown(String),
}

/// Characters of `RECONCILE.md` at most (spec §7.8).
pub const RECONCILE_MAX_CHARS: usize = 4_000;

const DECIDE_CHOICES: &str = "ADD | UPDATE f-…  | SUPERSEDE f-… | NOOP";

const HEADER: &str = "# Fact reconciliation\n\
\n\
For each candidate, replace the choice list after `decide:` with ONE choice:\n\
`ADD`, `UPDATE f-<id>`, `SUPERSEDE f-<id>` or `NOOP`. Leave a candidate as it is if you are not sure.\n\
\n";

fn is_fact_id(s: &str) -> bool {
    s.strip_prefix("f-")
        .is_some_and(|hex| !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One block of `RECONCILE.md` (spec §7.4 format).
pub fn render_candidate(c: &ReconcileCandidate) -> String {
    let mut out = format!(
        "{} ({}, {}): \"{}\"\n",
        c.id,
        c.rank.as_str(),
        c.trust.as_str(),
        one_line(&c.text)
    );
    for (fid, text, topic) in c.similar.iter().take(5) {
        out.push_str(&format!(
            "  similar: {fid} \"{}\" in {topic}\n",
            one_line(text)
        ));
    }
    out.push_str(&format!("  decide:  {DECIDE_CHOICES}\n\n"));
    out
}

/// `RECONCILE.md` for the candidates that fit in
/// [`RECONCILE_MAX_CHARS`]; returns the text and how many candidates it holds.
pub fn render_reconcile(candidates: &[ReconcileCandidate]) -> (String, usize) {
    let mut out = String::from(HEADER);
    let mut n = 0;
    for c in candidates {
        let block = render_candidate(c);
        if out.chars().count() + block.chars().count() > RECONCILE_MAX_CHARS {
            break;
        }
        out.push_str(&block);
        n += 1;
    }
    if n == 0 {
        out.push_str("(no candidates tonight)\n");
    }
    (out, n)
}

fn candidate_header(line: &str) -> Option<String> {
    let first = line.split_whitespace().next()?;
    let id = first.trim_end_matches(':');
    let rest = id.strip_prefix("c-")?;
    (!rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()) && !line.starts_with(' '))
        .then(|| id.to_string())
}

fn parse_decide(value: &str) -> Result<Decision, ParseError> {
    let value = value.trim().trim_matches('`').trim();
    if value.is_empty() || value.contains('|') {
        return Err(ParseError::Undecided);
    }
    let mut words = value.split_whitespace();
    let verb = words.next().unwrap_or_default().to_ascii_uppercase();
    let arg = words.next().map(|w| {
        w.trim_matches(|c: char| c == '`' || c == ',' || c == '.')
            .to_string()
    });
    let need_id = |arg: Option<String>| match arg {
        Some(id) if is_fact_id(&id) => Ok(id),
        _ => Err(ParseError::MissingId),
    };
    match verb.as_str() {
        "ADD" => Ok(Decision::Add),
        "NOOP" => Ok(Decision::Noop),
        "UPDATE" => need_id(arg).map(Decision::Update),
        "SUPERSEDE" => need_id(arg).map(Decision::Supersede),
        _ => Err(ParseError::Unknown(value.chars().take(40).collect())),
    }
}

/// Every candidate block in `text`, in file order, with its decision or why
/// there is none. A candidate id that appears twice is reported twice; the
/// caller treats the second as unknown.
pub fn parse_reconcile(text: &str) -> Vec<(String, Result<Decision, ParseError>)> {
    let mut out: Vec<(String, Result<Decision, ParseError>)> = Vec::new();
    let mut current: Option<(String, Option<Result<Decision, ParseError>>)> = None;
    let flush = |cur: Option<(String, Option<Result<Decision, ParseError>>)>,
                 out: &mut Vec<(String, Result<Decision, ParseError>)>| {
        if let Some((id, d)) = cur {
            out.push((id, d.unwrap_or(Err(ParseError::MissingDecideLine))));
        }
    };
    for line in text.lines() {
        if let Some(id) = candidate_header(line) {
            flush(current.take(), &mut out);
            current = Some((id, None));
            continue;
        }
        let trimmed = line.trim();
        if let (Some(value), Some((_, d))) = (trimmed.strip_prefix("decide:"), current.as_mut()) {
            if d.is_none() {
                *d = Some(parse_decide(value));
            }
        }
    }
    flush(current, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{Rank, Trust};

    fn cand() -> ReconcileCandidate {
        ReconcileCandidate {
            id: "c-07".into(),
            text: "CI takes 14 minutes on macOS".into(),
            rank: Rank::Bot,
            trust: Trust::Clean,
            similar: vec![(
                "f-2a91".into(),
                "CI takes 9 minutes on macOS".into(),
                "fct-ci-0b22".into(),
            )],
        }
    }

    #[test]
    fn rendered_block_is_undecided_until_filled_in() {
        let (text, n) = render_reconcile(&[cand()]);
        assert_eq!(n, 1);
        assert!(text.contains("c-07 (bot, clean): \"CI takes 14 minutes on macOS\""));
        assert!(text.contains("similar: f-2a91 \"CI takes 9 minutes on macOS\" in fct-ci-0b22"));
        assert_eq!(
            parse_reconcile(&text),
            vec![("c-07".to_string(), Err(ParseError::Undecided))]
        );
        let filled = text.replace(DECIDE_CHOICES, "SUPERSEDE f-2a91");
        assert_eq!(
            parse_reconcile(&filled),
            vec![("c-07".to_string(), Ok(Decision::Supersede("f-2a91".into())))]
        );
    }

    #[test]
    fn each_decision_and_each_error_parses() {
        let text = "c-1 (bot, clean): \"a\"\n  decide: ADD\n\
                    c-2 (bot, clean): \"b\"\n  decide: update f-0a1b\n\
                    c-3 (bot, clean): \"c\"\n  decide: `NOOP`\n\
                    c-4 (bot, clean): \"d\"\n  decide: SUPERSEDE\n\
                    c-5 (bot, clean): \"e\"\n  decide: MERGE f-1\n\
                    c-6 (bot, clean): \"f\"\n  similar: f-1 \"x\" in fct-a\n";
        let got = parse_reconcile(text);
        assert_eq!(got[0].1, Ok(Decision::Add));
        assert_eq!(got[1].1, Ok(Decision::Update("f-0a1b".into())));
        assert_eq!(got[2].1, Ok(Decision::Noop));
        assert_eq!(got[3].1, Err(ParseError::MissingId));
        assert!(matches!(got[4].1, Err(ParseError::Unknown(_))));
        assert_eq!(got[5].1, Err(ParseError::MissingDecideLine));
    }

    #[test]
    fn reconcile_file_stays_within_its_bound() {
        let many: Vec<_> = (0..200)
            .map(|i| ReconcileCandidate {
                id: format!("c-{i}"),
                ..cand()
            })
            .collect();
        let (text, n) = render_reconcile(&many);
        assert!(text.chars().count() <= RECONCILE_MAX_CHARS);
        assert!(n > 0 && n < 200);
    }
}
