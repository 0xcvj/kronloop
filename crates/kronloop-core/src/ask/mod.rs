//! "Ask me first" (spec `2026-11-27-kronbot-ask-first-design.md`): the
//! checker Claude Code's `PreToolUse` hook calls before every tool use, and
//! where its rules and requests are stored.
//!
//! `matcher` decides, in plain Rust and without I/O, whether a tool call
//! matches an enabled rule; `shell` splits a shell command line into simple
//! commands for it; `store` holds rules and requests. This is a seatbelt,
//! not a wall (spec §8).

pub mod boxing;
pub mod matcher;
pub mod shell;
pub mod store;

use matcher::{Rule, RuleKey};
use store::StoredRule;

/// Claude Code versions whose `PreToolUse` hook was checked by hand with
/// "Full access, ask first" (spec §4.3, step 0). Health warns on any other
/// installed version while an ask-first job exists; runs go on.
pub const ASK_FIRST_CHECKED_CLAUDE: &[&str] = &["2.1.332"];

/// The stored rules as the matcher takes them. Unknown keys and the box
/// keys (never stored, see `RuleKey::is_box_rule`) are skipped; a custom
/// rule keeps its pattern.
pub fn to_rules(stored: &[StoredRule]) -> Vec<Rule> {
    stored
        .iter()
        .filter_map(|s| {
            let key = RuleKey::parse(&s.key).filter(|k| !k.is_box_rule())?;
            Some(Rule {
                key,
                enabled: s.enabled,
                pattern: s.pattern.clone(),
            })
        })
        .collect()
}

/// The rule's name for logs and cards: its label, or for an own rule its
/// pattern (`RuleKey::label` only knows "Own pattern").
pub fn rule_name(key: &RuleKey, pattern: Option<&str>) -> String {
    match (key, pattern) {
        (RuleKey::Custom(_), Some(p)) if !p.trim().is_empty() => p.trim().to_string(),
        _ => key.label().to_string(),
    }
}

/// The words after "<bot> wants to" in a notification title.
pub fn rule_verb(key: &RuleKey, pattern: Option<&str>) -> String {
    match key {
        RuleKey::DeleteFolders => "delete a folder".into(),
        RuleKey::PushGit => "push to a remote".into(),
        RuleKey::SendMessages => "send a message".into(),
        RuleKey::SpendMoney => "spend money".into(),
        RuleKey::RunAsAdmin => "run as admin".into(),
        RuleKey::InstallSoftware => "install or remove software".into(),
        RuleKey::Custom(_) => match pattern.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => format!("run `{p}`"),
            None => "run a command that matches your rule".into(),
        },
        RuleKey::OutsideFolders => "write outside its folders".into(),
        RuleKey::OutsideBox => "run a command outside its box".into(),
        RuleKey::ProtectedName => "change git or tool settings".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_rules_skips_unknown_keys_and_keeps_patterns() {
        let stored = vec![
            StoredRule {
                key: "push_git".into(),
                enabled: false,
                pattern: None,
            },
            StoredRule {
                key: "nonsense".into(),
                enabled: true,
                pattern: None,
            },
            StoredRule {
                key: "custom:abc".into(),
                enabled: true,
                pattern: Some("terraform apply".into()),
            },
        ];
        assert_eq!(
            to_rules(&stored),
            vec![
                Rule {
                    key: RuleKey::PushGit,
                    enabled: false,
                    pattern: None
                },
                Rule {
                    key: RuleKey::Custom("abc".into()),
                    enabled: true,
                    pattern: Some("terraform apply".into())
                },
            ]
        );
    }

    #[test]
    fn rule_name_shows_own_pattern() {
        assert_eq!(rule_name(&RuleKey::PushGit, None), "Push to git");
        assert_eq!(
            rule_name(&RuleKey::Custom("x".into()), Some("kubectl delete")),
            "kubectl delete"
        );
        assert_eq!(rule_verb(&RuleKey::DeleteFolders, None), "delete a folder");
    }
}
