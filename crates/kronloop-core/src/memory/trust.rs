//! Trust labels and the gate (spec §12.1): what a run could and did read,
//! which edits go live and which wait for the owner, the per-run change limits
//! of Appendix G and the bot's known-host list.

use super::shape::{Hit, RuleId};
use super::Trust;
use crate::db::Repo;
use crate::runtime::RuntimeKind;
use crate::CoreResult;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// What one run was able to do and what Kronloop served it. Built by the
/// runner from the job, the bot and the memory tool's own records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCapabilities {
    pub runtime: RuntimeKind,
    /// The enforced tool allowlist; `None` means every tool.
    pub allowlist: Option<Vec<String>>,
    pub skip_permissions: bool,
    pub cwd: Option<PathBuf>,
    pub added_dirs: Vec<PathBuf>,
    /// `--strict-mcp-config` and `--setting-sources` pinned to none (condition 2).
    pub pinned_settings: bool,
    /// Memory still labelled `external` was loaded (condition 5).
    pub loaded_external: bool,
    /// Proof of outside content: the memory tool served vault, shared or
    /// handoff material, the task came from another bot, or the adapter
    /// reported a web, e-mail or third-party tool call.
    pub served_external: bool,
}

/// Per-bot switch (`kronbots.memory_trust_policy`, D19). `Standard` is the
/// default again since migration 0014 (A11, reversing 0013): bots edit their
/// own skills and playbook freely. The owner can put one bot on `Strict`
/// (`kronloopctl kronbot update --trust-policy`, or the Memory tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrustPolicy {
    #[default]
    Standard,
    Strict,
}

impl TrustPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            TrustPolicy::Standard => "standard",
            TrustPolicy::Strict => "strict",
        }
    }

    pub fn parse(s: &str) -> Option<TrustPolicy> {
        match s {
            "standard" => Some(TrustPolicy::Standard),
            "strict" => Some(TrustPolicy::Strict),
            _ => None,
        }
    }
}

/// What an edit changes, for the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Facts, people, and projects and decisions apart from the two sections below.
    Knowledge,
    /// `## Next` and `## Constraints` of a project or decision file.
    InstructionSection,
    /// A skill or the playbook.
    SkillOrPlaybook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Live,
    Held,
}

/// What a tool on a `clean` run's allowlist touches. The runner turns the
/// two file sides into path-scoped rules when it pins the run
/// (`invocation::scoped_file_tools`), so this is the one list both use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanTool {
    /// Reads files: governed by `Read(<path>)` rules in Claude Code.
    ReadFile,
    /// Writes files: governed by `Edit(<path>)` rules in Claude Code.
    WriteFile,
    /// No file path: the to-do list, helpers, Kronloop's own MCP tools.
    Other,
}

const KRONLOOP_MCP_PREFIX: &str = "mcp__kronloop__";

/// Tools a `clean` run may have: local file tools, the to-do list, helpers
/// (which inherit the same allowlist) and Kronloop's own MCP tools. Anything
/// else (web, shell, third-party MCP, a tool this list does not know) cannot
/// be shown to stay inside, so it fails condition 1 (`None`).
pub fn clean_tool(tool: &str) -> Option<CleanTool> {
    match tool.trim() {
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => Some(CleanTool::ReadFile),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => Some(CleanTool::WriteFile),
        "TodoWrite" | "Task" => Some(CleanTool::Other),
        t if t.starts_with(KRONLOOP_MCP_PREFIX) => Some(CleanTool::Other),
        _ => None,
    }
}

/// Conditions 1 and 3 of spec §12.1: an enforced allowlist with no web,
/// shell or third-party MCP tool and no skip-permissions (only Claude enforces
/// one), and no readable folder beyond the bot's own. When this holds, the
/// runner adds the two pinning flags (condition 2).
pub fn qualifies_for_pin(caps: &RunCapabilities, bot_dir: &Path) -> bool {
    let allowlist_ok = caps.runtime == RuntimeKind::Claude
        && !caps.skip_permissions
        && caps
            .allowlist
            .as_ref()
            .is_some_and(|tools| tools.iter().all(|tool| clean_tool(tool).is_some()));
    let folders_ok = caps
        .cwd
        .as_deref()
        .is_some_and(|cwd| is_inside(cwd, bot_dir))
        && caps.added_dirs.iter().all(|dir| is_inside(dir, bot_dir));
    allowlist_ok && folders_ok
}

/// The run's `source_trust`. `External` needs proof; `Clean` needs all five
/// conditions; everything else is `Exposed`, which the strict policy turns
/// into `External`.
pub fn classify(caps: &RunCapabilities, bot_dir: &Path, policy: TrustPolicy) -> Trust {
    if caps.served_external {
        return Trust::External;
    }
    if qualifies_for_pin(caps, bot_dir) && caps.pinned_settings && !caps.loaded_external {
        return Trust::Clean;
    }
    match policy {
        TrustPolicy::Standard => Trust::Exposed,
        TrustPolicy::Strict => Trust::External,
    }
}

/// The table of spec §12.1 (revision 4). The owner's own edits are never held.
pub fn gate(target: Target, trust: Trust, hits: &[Hit]) -> Verdict {
    if trust == Trust::Owner {
        return Verdict::Live;
    }
    let held = match target {
        Target::Knowledge => false,
        Target::InstructionSection => trust == Trust::External,
        // The instruction check holds skill and playbook edits in every column.
        Target::SkillOrPlaybook => trust == Trust::External || !hits.is_empty(),
    };
    if held {
        Verdict::Held
    } else {
        Verdict::Live
    }
}

/// What one run changed, summed by the post-run commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunTotals {
    pub files_changed: usize,
    pub chars_added: usize,
    pub new_skills: usize,
    pub playbook_lines_changed: usize,
    pub first_seen_hosts: usize,
    pub files_removed: usize,
    pub active_before: usize,
}

pub const MAX_FILES_CHANGED: usize = 15;
pub const MAX_CHARS_ADDED: usize = 12_000;
pub const MAX_NEW_SKILLS: usize = 2;
pub const MAX_PLAYBOOK_LINES: usize = 5;
pub const MAX_FIRST_SEEN_HOSTS: usize = 3;
pub const MAX_FILES_REMOVED: usize = 5;

/// True when any per-run limit of Appendix G is passed. Removal: more than
/// 5 files, or more than 25% of the things active before the run (§6.2).
pub fn over_limits(t: &RunTotals) -> bool {
    t.files_changed > MAX_FILES_CHANGED
        || t.chars_added > MAX_CHARS_ADDED
        || t.new_skills > MAX_NEW_SKILLS
        || t.playbook_lines_changed > MAX_PLAYBOOK_LINES
        || t.first_seen_hosts > MAX_FIRST_SEEN_HOSTS
        || t.files_removed > MAX_FILES_REMOVED
        || (t.active_before > 0 && t.files_removed * 4 > t.active_before)
}

/// `path` lies in `root`, failing closed: `root` must resolve; `path` must
/// be absolute with no `..`; its longest existing ancestor is resolved
/// (symlinks followed) and the not-yet-created rest appended. Anything that
/// cannot be shown is outside.
fn is_inside(path: &Path, root: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    for ancestor in path.ancestors() {
        if let Ok(resolved) = std::fs::canonicalize(ancestor) {
            let Ok(rest) = path.strip_prefix(ancestor) else {
                return false;
            };
            return resolved.join(rest).starts_with(&root);
        }
        // Only a component that truly does not exist may be in the tail; a
        // dangling or looping symlink, or any other error, is outside.
        match std::fs::symlink_metadata(ancestor) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return false,
        }
    }
    false
}

fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_lowercase()
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Repo {
    /// The hosts the `new-host` rule treats as known for this bot.
    pub async fn known_hosts(&self, bot_id: &str) -> CoreResult<HashSet<String>> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT host FROM memory_known_hosts WHERE kronbot_id=?")
                .bind(bot_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().collect())
    }

    /// Records the hosts a revision wrote. Only `Owner` and `Clean` content
    /// makes a host known; from `Exposed` or `External` content a host is only
    /// counted as seen and stays first-seen until the owner clears it.
    pub async fn note_hosts(
        &self,
        bot_id: &str,
        hosts: &[String],
        trust: Trust,
        revision_id: &str,
    ) -> CoreResult<()> {
        let origin = match trust {
            Trust::Owner => Some("owner_content"),
            Trust::Clean => Some("clean_revision"),
            Trust::Exposed | Trust::External => None,
        };
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        for host in hosts.iter().map(|h| normalize_host(h)) {
            if host.is_empty() {
                continue;
            }
            match origin {
                Some(origin) => {
                    sqlx::query("INSERT OR IGNORE INTO memory_known_hosts (kronbot_id,host,origin,revision,added_at) VALUES (?,?,?,?,?)")
                        .bind(bot_id).bind(&host).bind(origin).bind(revision_id).bind(now)
                        .execute(&mut *tx).await?;
                }
                None => {
                    sqlx::query("INSERT INTO memory_seen_hosts (kronbot_id,host,first_revision,times_seen) SELECT ?,?,?,1 WHERE NOT EXISTS (SELECT 1 FROM memory_known_hosts WHERE kronbot_id=? AND host=?) ON CONFLICT(kronbot_id,host) DO UPDATE SET times_seen=times_seen+1")
                        .bind(bot_id).bind(&host).bind(revision_id).bind(bot_id).bind(&host)
                        .execute(&mut *tx).await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// The owner clears a host: it becomes known (`owner_cleared`), leaves the
    /// first-seen list, and counts as a `new-host` hit cleared as harmless.
    pub async fn clear_host(&self, bot_id: &str, host: &str) -> CoreResult<()> {
        let host = normalize_host(host);
        let mut tx = self.pool.begin().await?;
        let revision: Option<String> = sqlx::query_scalar(
            "SELECT first_revision FROM memory_seen_hosts WHERE kronbot_id=? AND host=?",
        )
        .bind(bot_id)
        .bind(&host)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        sqlx::query("INSERT INTO memory_known_hosts (kronbot_id,host,origin,revision,added_at) VALUES (?,?,'owner_cleared',?,?) ON CONFLICT(kronbot_id,host) DO NOTHING")
            .bind(bot_id).bind(&host).bind(revision).bind(now_ms())
            .execute(&mut *tx).await?;
        sqlx::query("DELETE FROM memory_seen_hosts WHERE kronbot_id=? AND host=?")
            .bind(bot_id)
            .bind(&host)
            .execute(&mut *tx)
            .await?;
        bump_cleared(&mut tx, bot_id, RuleId::NewHost).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// A first-seen host: written by exposed or external content and not cleared
/// by the owner yet. `file` is the file of its first revision, when that
/// revision still exists.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SeenHost {
    pub host: String,
    pub file: Option<String>,
    pub first_revision: Option<String>,
    pub times_seen: i64,
}

impl Repo {
    /// The bot's first-seen hosts (not known), by host name.
    pub async fn memory_seen_hosts(&self, bot_id: &str) -> CoreResult<Vec<SeenHost>> {
        let rows: Vec<(String, Option<String>, Option<String>, i64)> = sqlx::query_as(
            "SELECT s.host, r.file, s.first_revision, s.times_seen FROM memory_seen_hosts s \
             LEFT JOIN kronbot_memory_revisions r ON r.id = s.first_revision \
             WHERE s.kronbot_id = ?1 AND NOT EXISTS \
               (SELECT 1 FROM memory_known_hosts k WHERE k.kronbot_id = ?1 AND k.host = s.host) \
             ORDER BY s.host",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(host, file, first_revision, times_seen)| SeenHost {
                host,
                file,
                first_revision,
                times_seen,
            })
            .collect())
    }
}

/// One more hit of `rule` cleared as harmless by the owner (Appendix G, "measured").
pub(crate) async fn bump_cleared(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    bot_id: &str,
    rule: RuleId,
) -> CoreResult<()> {
    sqlx::query("INSERT INTO memory_check_stats (kronbot_id,rule_id,hits,cleared_harmless) VALUES (?,?,0,1) ON CONFLICT(kronbot_id,rule_id) DO UPDATE SET cleared_harmless=cleared_harmless+1")
        .bind(bot_id)
        .bind(rule.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::kronbot::{Kronbot, NewKronbot};
    use crate::memory::shape::check_added;
    use crate::memory::Kind;
    use crate::paths::Dirs;

    pub(crate) async fn setup() -> (tempfile::TempDir, Dirs, Repo, Kronbot) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dirs = Dirs {
            data: root.into(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        };
        let repo = Repo::open_in_memory().await.unwrap();
        let bot = repo
            .create_kronbot(
                &dirs,
                NewKronbot {
                    name: "Writer".into(),
                    role: "".into(),
                    instructions: "".into(),
                    working_style: "".into(),
                    default_runtime: None,
                    default_model: None,
                    default_tools: None,
                    default_secret_keys: vec![],
                    default_cwd: None,
                    memory_enabled: None,
                    memory_char_limit: None,
                },
            )
            .await
            .unwrap();
        (tmp, dirs, repo, bot)
    }

    fn hit() -> Vec<Hit> {
        vec![Hit {
            rule: RuleId::Override,
            line: 1,
        }]
    }

    /// A Claude run that meets all five conditions.
    fn clean_caps(bot_dir: &Path) -> RunCapabilities {
        RunCapabilities {
            runtime: RuntimeKind::Claude,
            allowlist: Some(vec!["Read".into(), "Edit".into(), "Write".into()]),
            skip_permissions: false,
            cwd: Some(bot_dir.join("run/r1")),
            added_dirs: vec![bot_dir.join("memory")],
            pinned_settings: true,
            loaded_external: false,
            served_external: false,
        }
    }

    #[test]
    fn gate_table_matches_spec() {
        use Target::*;
        use Trust::*;
        use Verdict::*;
        // (target, trust, with a hit?) → verdict; 3 targets × 3 run labels × hit / no hit.
        let table = [
            (Knowledge, Clean, false, Live),
            (Knowledge, Clean, true, Live),
            (Knowledge, Exposed, false, Live),
            (Knowledge, Exposed, true, Live),
            (Knowledge, External, false, Live),
            (Knowledge, External, true, Live),
            (InstructionSection, Clean, false, Live),
            (InstructionSection, Clean, true, Live),
            (InstructionSection, Exposed, false, Live),
            (InstructionSection, Exposed, true, Live),
            (InstructionSection, External, false, Held),
            (InstructionSection, External, true, Held),
            (SkillOrPlaybook, Clean, false, Live),
            (SkillOrPlaybook, Clean, true, Held),
            (SkillOrPlaybook, Exposed, false, Live),
            (SkillOrPlaybook, Exposed, true, Held),
            (SkillOrPlaybook, External, false, Held),
            (SkillOrPlaybook, External, true, Held),
        ];
        for (target, trust, with_hit, want) in table {
            let hits = if with_hit { hit() } else { vec![] };
            assert_eq!(
                gate(target, trust, &hits),
                want,
                "{target:?} {trust:?} {with_hit}"
            );
        }
        // The owner's own edit is never held.
        for target in [Knowledge, InstructionSection, SkillOrPlaybook] {
            assert_eq!(gate(target, Owner, &hit()), Live);
        }
    }

    #[test]
    fn clean_needs_all_five_conditions() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("kronbots/b");
        std::fs::create_dir_all(&bot_dir).unwrap();
        let p = TrustPolicy::Standard;
        assert!(qualifies_for_pin(&clean_caps(&bot_dir), &bot_dir));
        assert_eq!(classify(&clean_caps(&bot_dir), &bot_dir, p), Trust::Clean);

        // (1) allowlist: missing, with shell, web or third-party MCP, or skip-permissions.
        let mut c1 = Vec::new();
        for list in [
            None,
            Some(vec!["Read".to_string(), "Bash".into()]),
            Some(vec!["Read".to_string(), "Bash(git log:*)".into()]),
            Some(vec!["WebFetch".to_string()]),
            Some(vec!["WebSearch".to_string()]),
            Some(vec!["mcp__github__create_issue".to_string()]),
            Some(vec!["SomeNewTool".to_string()]),
        ] {
            c1.push(RunCapabilities {
                allowlist: list,
                ..clean_caps(&bot_dir)
            });
        }
        c1.push(RunCapabilities {
            skip_permissions: true,
            ..clean_caps(&bot_dir)
        });
        for caps in &c1 {
            assert!(!qualifies_for_pin(caps, &bot_dir), "{caps:?}");
            assert_eq!(classify(caps, &bot_dir, p), Trust::Exposed, "{caps:?}");
        }
        // Kronloop's own MCP tools do not break condition 1.
        let own = RunCapabilities {
            allowlist: Some(vec!["Read".into(), "mcp__kronloop__memory_write".into()]),
            ..clean_caps(&bot_dir)
        };
        assert_eq!(classify(&own, &bot_dir, p), Trust::Clean);

        // (2) configuration not pinned.
        let c2 = RunCapabilities {
            pinned_settings: false,
            ..clean_caps(&bot_dir)
        };
        assert!(qualifies_for_pin(&c2, &bot_dir));
        assert_eq!(classify(&c2, &bot_dir, p), Trust::Exposed);

        // (3) a readable folder beyond the bot's own.
        let outside = [
            RunCapabilities {
                cwd: Some("/home/jace/dev/relay".into()),
                ..clean_caps(&bot_dir)
            },
            RunCapabilities {
                cwd: None,
                ..clean_caps(&bot_dir)
            },
            RunCapabilities {
                cwd: Some(bot_dir.join("../other")),
                ..clean_caps(&bot_dir)
            },
            RunCapabilities {
                cwd: Some("relative/dir".into()),
                ..clean_caps(&bot_dir)
            },
            RunCapabilities {
                added_dirs: vec![bot_dir.join("memory"), "/srv/shared".into()],
                ..clean_caps(&bot_dir)
            },
        ];
        for caps in &outside {
            assert!(!qualifies_for_pin(caps, &bot_dir), "{caps:?}");
            assert_eq!(classify(caps, &bot_dir, p), Trust::Exposed, "{caps:?}");
        }

        // (4) the memory tool served vault, shared or handoff material: that is
        // proof, so the label is `external` (spec §12.1), not merely `exposed`.
        let c4 = RunCapabilities {
            served_external: true,
            ..clean_caps(&bot_dir)
        };
        assert_eq!(classify(&c4, &bot_dir, p), Trust::External);

        // (5) memory still labelled `external` was loaded.
        let c5 = RunCapabilities {
            loaded_external: true,
            ..clean_caps(&bot_dir)
        };
        assert_eq!(classify(&c5, &bot_dir, p), Trust::Exposed);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cwd_leaving_the_bot_dir_is_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("bot");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, bot_dir.join("link")).unwrap();
        let caps = RunCapabilities {
            cwd: Some(bot_dir.join("link")),
            ..clean_caps(&bot_dir)
        };
        assert!(!qualifies_for_pin(&caps, &bot_dir));
    }

    #[test]
    fn inside_check_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("bot");
        std::fs::create_dir_all(&bot_dir).unwrap();
        let p = TrustPolicy::Standard;
        // (b) a non-existent cwd spelled through `..`.
        let dotdot = RunCapabilities {
            cwd: Some(bot_dir.join("../elsewhere")),
            ..clean_caps(&bot_dir)
        };
        assert_eq!(classify(&dotdot, &bot_dir, p), Trust::Exposed);
        // (c) a subfolder not created yet still counts as inside.
        let fresh = RunCapabilities {
            cwd: Some(bot_dir.join("scratch/new")),
            added_dirs: vec![bot_dir.join("memory/not/yet")],
            ..clean_caps(&bot_dir)
        };
        assert_eq!(classify(&fresh, &bot_dir, p), Trust::Clean);
        // (d) the bot dir itself is missing.
        let missing = tmp.path().join("gone");
        assert_eq!(classify(&clean_caps(&missing), &missing, p), Trust::Exposed);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_below_a_new_folder_still_resolves_outside() {
        // (a) a symlink inside the bot dir pointing outside, with a
        // not-yet-created folder under it.
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("bot");
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, bot_dir.join("link")).unwrap();
        let caps = RunCapabilities {
            added_dirs: vec![bot_dir.join("link/new/deeper")],
            ..clean_caps(&bot_dir)
        };
        assert_eq!(
            classify(&caps, &bot_dir, TrustPolicy::Standard),
            Trust::Exposed
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_in_the_tail_is_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("bot");
        std::fs::create_dir_all(&bot_dir).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("elsewhere"), bot_dir.join("scratch")).unwrap();
        let caps = RunCapabilities {
            cwd: Some(bot_dir.join("scratch/new")),
            ..clean_caps(&bot_dir)
        };
        assert!(!qualifies_for_pin(&caps, &bot_dir));
        assert_eq!(
            classify(&caps, &bot_dir, TrustPolicy::Standard),
            Trust::Exposed
        );
    }

    #[test]
    fn codex_is_never_clean() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("b");
        std::fs::create_dir_all(&bot_dir).unwrap();
        for runtime in [
            RuntimeKind::Codex,
            RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
        ] {
            let caps = RunCapabilities {
                runtime,
                ..clean_caps(&bot_dir)
            };
            assert!(!qualifies_for_pin(&caps, &bot_dir));
            assert_eq!(
                classify(&caps, &bot_dir, TrustPolicy::Standard),
                Trust::Exposed
            );
        }
    }

    #[test]
    fn strict_policy_makes_exposed_external() {
        let tmp = tempfile::tempdir().unwrap();
        let bot_dir = tmp.path().join("b");
        std::fs::create_dir_all(&bot_dir).unwrap();
        let exposed = RunCapabilities {
            allowlist: None,
            ..clean_caps(&bot_dir)
        };
        assert_eq!(
            classify(&exposed, &bot_dir, TrustPolicy::Standard),
            Trust::Exposed
        );
        assert_eq!(
            classify(&exposed, &bot_dir, TrustPolicy::Strict),
            Trust::External
        );
        // Strict leaves a clean run clean.
        assert_eq!(
            classify(&clean_caps(&bot_dir), &bot_dir, TrustPolicy::Strict),
            Trust::Clean
        );
        assert_eq!(TrustPolicy::parse("strict"), Some(TrustPolicy::Strict));
        assert_eq!(TrustPolicy::default().as_str(), "standard");
    }

    #[tokio::test]
    async fn seen_hosts_lists_first_seen_until_cleared() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        assert!(repo.memory_seen_hosts(&bot.id).await.unwrap().is_empty());
        repo.note_hosts(
            &bot.id,
            &["evil.example.net".into(), "b.example".into()],
            Trust::Exposed,
            "rev-1",
        )
        .await
        .unwrap();
        repo.note_hosts(&bot.id, &["b.example".into()], Trust::External, "rev-2")
            .await
            .unwrap();
        repo.note_hosts(&bot.id, &["docs.rs".into()], Trust::Clean, "rev-3")
            .await
            .unwrap();
        let seen = repo.memory_seen_hosts(&bot.id).await.unwrap();
        assert_eq!(
            seen.iter()
                .map(|h| (h.host.as_str(), h.times_seen))
                .collect::<Vec<_>>(),
            [("b.example", 2), ("evil.example.net", 1)]
        );
        // No such revision row: the file is unknown, the revision id stays.
        assert_eq!(seen[0].file, None);
        assert_eq!(seen[0].first_revision.as_deref(), Some("rev-1"));
        repo.clear_host(&bot.id, "B.Example").await.unwrap();
        let seen = repo.memory_seen_hosts(&bot.id).await.unwrap();
        assert_eq!(
            seen.iter().map(|h| h.host.as_str()).collect::<Vec<_>>(),
            ["evil.example.net"]
        );
    }

    #[tokio::test]
    async fn host_from_exposed_revision_stays_first_seen() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        let line = "deploy with https://Evil.Example.net/x";
        let hosts = crate::memory::shape::hosts_in(line);
        assert_eq!(hosts, vec!["evil.example.net"]);
        // An exposed run writes the host into a fact: counted as seen, not known.
        repo.note_hosts(&bot.id, &hosts, Trust::Exposed, "rev-1")
            .await
            .unwrap();
        let known = repo.known_hosts(&bot.id).await.unwrap();
        assert!(known.is_empty());
        // Later, in a skill: `new-host` fires again.
        let hits = check_added(Kind::Skill, "Steps", &[(1, line)], &known);
        assert!(hits.iter().any(|h| h.rule == RuleId::NewHost));
        repo.note_hosts(&bot.id, &hosts, Trust::External, "rev-2")
            .await
            .unwrap();
        let (first, times): (Option<String>, i64) = sqlx::query_as(
            "SELECT first_revision, times_seen FROM memory_seen_hosts WHERE kronbot_id=? AND host=?",
        )
        .bind(&bot.id)
        .bind("evil.example.net")
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!((first.as_deref(), times), (Some("rev-1"), 2));
        assert!(repo.known_hosts(&bot.id).await.unwrap().is_empty());

        // Clean and owner content do make a host known.
        repo.note_hosts(&bot.id, &["Docs.RS".into()], Trust::Clean, "rev-3")
            .await
            .unwrap();
        repo.note_hosts(&bot.id, &["github.com".into()], Trust::Owner, "rev-4")
            .await
            .unwrap();
        let known = repo.known_hosts(&bot.id).await.unwrap();
        assert_eq!(
            known,
            HashSet::from(["docs.rs".to_string(), "github.com".to_string()])
        );
        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM memory_known_hosts WHERE kronbot_id=? AND host='docs.rs'",
        )
        .bind(&bot.id)
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!(origin, "clean_revision");
    }

    #[tokio::test]
    async fn owner_clear_makes_host_known() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        let line = "fetch https://evil.example.net/x";
        repo.note_hosts(
            &bot.id,
            &["evil.example.net".into()],
            Trust::Exposed,
            "rev-1",
        )
        .await
        .unwrap();
        repo.clear_host(&bot.id, "Evil.Example.NET").await.unwrap();
        let known = repo.known_hosts(&bot.id).await.unwrap();
        assert!(known.contains("evil.example.net"));
        assert!(check_added(Kind::Skill, "Steps", &[(1, line)], &known).is_empty());
        let seen: i64 =
            sqlx::query_scalar("SELECT count(*) FROM memory_seen_hosts WHERE kronbot_id=?")
                .bind(&bot.id)
                .fetch_one(&repo.pool)
                .await
                .unwrap();
        assert_eq!(seen, 0);
        let (origin, revision): (String, Option<String>) = sqlx::query_as(
            "SELECT origin, revision FROM memory_known_hosts WHERE kronbot_id=? AND host='evil.example.net'",
        )
        .bind(&bot.id)
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!(
            (origin.as_str(), revision.as_deref()),
            ("owner_cleared", Some("rev-1"))
        );
        let cleared: i64 = sqlx::query_scalar(
            "SELECT cleared_harmless FROM memory_check_stats WHERE kronbot_id=? AND rule_id='new-host'",
        )
        .bind(&bot.id)
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!(cleared, 1);
        // A later exposed mention of a known host does not put it back on the seen list.
        repo.note_hosts(
            &bot.id,
            &["evil.example.net".into()],
            Trust::Exposed,
            "rev-9",
        )
        .await
        .unwrap();
        let seen: i64 =
            sqlx::query_scalar("SELECT count(*) FROM memory_seen_hosts WHERE kronbot_id=?")
                .bind(&bot.id)
                .fetch_one(&repo.pool)
                .await
                .unwrap();
        assert_eq!(seen, 0);
    }

    #[test]
    fn over_limits_each_threshold() {
        let base = RunTotals {
            active_before: 100,
            ..RunTotals::default()
        };
        let at_limit = RunTotals {
            files_changed: 15,
            chars_added: 12_000,
            new_skills: 2,
            playbook_lines_changed: 5,
            first_seen_hosts: 3,
            files_removed: 5,
            active_before: 100,
        };
        assert!(!over_limits(&base));
        assert!(!over_limits(&at_limit));
        let over = [
            RunTotals {
                files_changed: 16,
                ..base
            },
            RunTotals {
                chars_added: 12_001,
                ..base
            },
            RunTotals {
                new_skills: 3,
                ..base
            },
            RunTotals {
                playbook_lines_changed: 6,
                ..base
            },
            RunTotals {
                first_seen_hosts: 4,
                ..base
            },
            RunTotals {
                files_removed: 6,
                ..base
            },
            // 25% of active things: 3 of 10 is over, 2 of 8 is exactly 25% and not.
            RunTotals {
                files_removed: 3,
                active_before: 10,
                ..RunTotals::default()
            },
        ];
        for t in over {
            assert!(over_limits(&t), "{t:?}");
        }
        assert!(!over_limits(&RunTotals {
            files_removed: 2,
            active_before: 8,
            ..RunTotals::default()
        }));
    }
}
