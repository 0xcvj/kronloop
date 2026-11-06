use crate::{db::Repo, kronbot::Kronbot, paths::Dirs, CoreResult};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone)]
pub struct MemorySnapshot {
    pub files: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum RevisionSource {
    Run,
    Manual,
    Revert,
}

impl RevisionSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Manual => "manual",
            Self::Revert => "revert",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct Revision {
    pub id: String,
    pub kronbot_id: String,
    pub run_id: Option<String>,
    pub source: RevisionSource,
    pub file: String,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub snapshot_path: String,
    pub diff: String,
    pub over_budget: bool,
    pub created_at: i64,
}

fn read_optional(path: &Path) -> CoreResult<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn hash(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

/// HISTORY.md belongs to Kronloop and is deliberately excluded.
pub fn snapshot(dirs: &Dirs, kronbot_id: &str) -> CoreResult<MemorySnapshot> {
    let content = read_optional(&dirs.kronbot_memory_dir(kronbot_id).join("MEMORY.md"))?;
    dirs.ensure_kronbot(kronbot_id)?;
    Ok(MemorySnapshot {
        files: BTreeMap::from([("MEMORY.md".into(), content)]),
    })
}

impl Repo {
    async fn record_memory_revision(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        before: Option<&str>,
        after: Option<&str>,
        source: RevisionSource,
        run_id: Option<&str>,
    ) -> CoreResult<Revision> {
        let id = uuid::Uuid::now_v7().to_string();
        let snapshot_path = dirs
            .kronbot_snapshots_dir(&bot.id)
            .join(format!("{id}-MEMORY.md"));
        std::fs::create_dir_all(dirs.kronbot_snapshots_dir(&bot.id))?;
        std::fs::write(&snapshot_path, before.unwrap_or(""))?;
        let diff = similar::TextDiff::from_lines(before.unwrap_or(""), after.unwrap_or(""))
            .unified_diff()
            .header("before", "after")
            .to_string();
        let revision = Revision {
            id,
            kronbot_id: bot.id.clone(),
            run_id: run_id.map(str::to_owned),
            source,
            file: "MEMORY.md".into(),
            before_hash: before.map(hash),
            after_hash: after.map(hash),
            snapshot_path: snapshot_path.to_string_lossy().into_owned(),
            diff,
            over_budget: after.unwrap_or("").chars().count() as i64 > bot.memory_char_limit,
            created_at: chrono::Utc::now().timestamp_millis(),
        };
        let result = sqlx::query("INSERT INTO kronbot_memory_revisions (id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,over_budget,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&revision.id).bind(&revision.kronbot_id).bind(&revision.run_id).bind(source.as_str())
            .bind(&revision.file).bind(&revision.before_hash).bind(&revision.after_hash)
            .bind(&revision.snapshot_path).bind(&revision.diff).bind(revision.over_budget).bind(revision.created_at)
            .execute(&self.pool).await;
        if let Err(e) = result {
            let _ = std::fs::remove_file(snapshot_path);
            return Err(e.into());
        }
        Ok(revision)
    }

    pub async fn commit_memory_changes(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        before: &MemorySnapshot,
        source: RevisionSource,
        run_id: Option<&str>,
    ) -> CoreResult<Vec<Revision>> {
        let old = before.files.get("MEMORY.md").and_then(Option::as_deref);
        let after = read_optional(&dirs.kronbot_memory_dir(&bot.id).join("MEMORY.md"))?;
        let mut revisions = vec![];
        if old != after.as_deref() {
            revisions.push(
                self.record_memory_revision(dirs, bot, old, after.as_deref(), source, run_id)
                    .await?,
            );
        }
        // Capture absence in the ledger before recreating the file for the next run.
        dirs.ensure_kronbot(&bot.id)?;
        Ok(revisions)
    }

    pub async fn list_memory_revisions(
        &self,
        kronbot_id: &str,
        limit: i64,
    ) -> CoreResult<Vec<Revision>> {
        Ok(sqlx::query_as("SELECT * FROM kronbot_memory_revisions WHERE kronbot_id=? ORDER BY created_at DESC,id DESC LIMIT ?")
            .bind(kronbot_id).bind(limit.clamp(0, 1000)).fetch_all(&self.pool).await?)
    }

    pub async fn list_run_memory_revisions(&self, run_id: &str) -> CoreResult<Vec<Revision>> {
        Ok(sqlx::query_as("SELECT * FROM kronbot_memory_revisions WHERE run_id=? ORDER BY created_at DESC,id DESC")
            .bind(run_id).fetch_all(&self.pool).await?)
    }

    pub async fn get_memory_revision(&self, revision_id: &str) -> CoreResult<Revision> {
        Ok(
            sqlx::query_as("SELECT * FROM kronbot_memory_revisions WHERE id=?")
                .bind(revision_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn revert_memory(&self, dirs: &Dirs, revision_id: &str) -> CoreResult<Revision> {
        let revision = self.get_memory_revision(revision_id).await?;
        let bot = self.get_kronbot(&revision.kronbot_id).await?;
        let content = std::fs::read_to_string(&revision.snapshot_path)?;
        let path = dirs.kronbot_memory_dir(&bot.id).join("MEMORY.md");
        let before = read_optional(&path)?;
        dirs.ensure_kronbot(&bot.id)?;
        std::fs::write(&path, &content)?;
        // A confirmed revert is recorded even if the file already equals the target.
        match self
            .record_memory_revision(
                dirs,
                &bot,
                before.as_deref(),
                Some(&content),
                RevisionSource::Revert,
                None,
            )
            .await
        {
            Ok(rev) => Ok(rev),
            Err(e) => {
                restore(&path, before.as_deref())?;
                Err(e)
            }
        }
    }

    pub async fn write_memory_manual(
        &self,
        dirs: &Dirs,
        kronbot_id: &str,
        content: &str,
    ) -> CoreResult<Option<Revision>> {
        let bot = self.get_kronbot(kronbot_id).await?;
        let before = snapshot(dirs, &bot.id)?;
        let path = dirs.kronbot_memory_dir(&bot.id).join("MEMORY.md");
        std::fs::write(&path, content)?;
        match self
            .commit_memory_changes(dirs, &bot, &before, RevisionSource::Manual, None)
            .await
        {
            Ok(mut revs) => Ok(revs.pop()),
            Err(e) => {
                restore(
                    &path,
                    before.files.get("MEMORY.md").and_then(Option::as_deref),
                )?;
                Err(e)
            }
        }
    }
}

fn restore(path: &Path, content: Option<&str>) -> CoreResult<()> {
    if let Some(content) = content {
        std::fs::write(path, content)?;
    } else if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub fn prepend_history(dirs: &Dirs, kronbot_id: &str, line: &str) -> CoreResult<()> {
    dirs.ensure_kronbot(kronbot_id)?;
    let path = dirs.kronbot_memory_dir(kronbot_id).join("HISTORY.md");
    let old = std::fs::read_to_string(&path)?;
    let lines: Vec<_> = line.lines().chain(old.lines()).take(30).collect();
    std::fs::write(path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}

pub fn looks_like_secret(line: &str) -> bool {
    const PREFIXES: [&str; 10] = [
        "sk-",
        "sk_live_",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "glpat-",
        "AKIA",
    ];
    line.split_whitespace().any(|token| {
        token == "-----BEGIN"
            || (token.chars().count() >= 20
                && PREFIXES.iter().any(|prefix| token.starts_with(prefix)))
            || (token.len() >= 32
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-+/=".contains(&b))
                && token.bytes().any(|b| b.is_ascii_alphabetic())
                && token.bytes().any(|b| b.is_ascii_digit()))
    })
}

/// Audit metadata contains line numbers only; memory text never enters the audit log.
pub fn run_audit_events(
    kronbot_id: &str,
    job_id: &str,
    run_id: &str,
    revisions: &[Revision],
    content: &str,
) -> Vec<crate::audit::AuditEvent> {
    use crate::audit::{AuditContext, AuditEvent};
    let line_numbers: Vec<usize> = content
        .lines()
        .enumerate()
        .filter_map(|(index, line)| looks_like_secret(line).then_some(index + 1))
        .collect();
    let event = AuditEvent {
        ts: chrono::Utc::now(),
        action: "kronbot_memory_changed".into(),
        key_name: None,
        principal: "local".into(),
        context: AuditContext::JobRun {
            job_id: job_id.into(),
            run_id: run_id.into(),
        },
        detail: None,
        success: true,
        error: None,
    };
    let mut events = vec![];
    for revision in revisions {
        events.push(AuditEvent {
            detail: Some(
                serde_json::json!({ "kronbot_id": kronbot_id, "run_id": run_id,
                "revision_id": revision.id, "over_budget": revision.over_budget }),
            ),
            ..event.clone()
        });
    }
    if !line_numbers.is_empty() {
        events.push(AuditEvent { action: "kronbot_memory_secret_suspect".into(),
            detail: Some(serde_json::json!({ "kronbot_id": kronbot_id, "run_id": run_id,
                "revision_id": revisions.last().map(|revision| &revision.id), "line_numbers": line_numbers })), ..event });
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kronbot::NewKronbot;
    async fn setup() -> (tempfile::TempDir, Dirs, Repo, Kronbot) {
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
    #[tokio::test]
    async fn unchanged_memory_records_nothing() {
        let (_tmp, d, r, b) = setup().await;
        let before = snapshot(&d, &b.id).unwrap();
        assert!(r
            .commit_memory_changes(&d, &b, &before, RevisionSource::Run, None)
            .await
            .unwrap()
            .is_empty());
        assert!(r.list_memory_revisions(&b.id, 50).await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn edit_records_revision_with_diff_and_hashes() {
        let (_tmp, d, r, b) = setup().await;
        let path = d.kronbot_memory_dir(&b.id).join("MEMORY.md");
        std::fs::write(&path, "old\n").unwrap();
        let before = snapshot(&d, &b.id).unwrap();
        std::fs::write(&path, "new\n").unwrap();
        let revs = r
            .commit_memory_changes(&d, &b, &before, RevisionSource::Run, None)
            .await
            .unwrap();
        let rev = &revs[0];
        assert_eq!(revs.len(), 1);
        assert_eq!(rev.before_hash, Some(hash("old\n")));
        assert_eq!(rev.after_hash, Some(hash("new\n")));
        assert!(rev.diff.contains("-old\n+new\n"));
        assert!(rev.diff.starts_with("--- before\n+++ after\n"));
        assert_eq!(
            std::fs::read_to_string(&rev.snapshot_path).unwrap(),
            "old\n"
        );
        assert_eq!(
            r.list_memory_revisions(&b.id, 50).await.unwrap()[0].id,
            rev.id
        );
    }
    #[tokio::test]
    async fn revert_restores_before_and_records_revert() {
        let (_tmp, d, r, b) = setup().await;
        r.write_memory_manual(&d, &b.id, "first\n").await.unwrap();
        let rev = r
            .write_memory_manual(&d, &b.id, "second\n")
            .await
            .unwrap()
            .unwrap();
        r.write_memory_manual(&d, &b.id, "third\n").await.unwrap();
        let reverted = r.revert_memory(&d, &rev.id).await.unwrap();
        assert_eq!(reverted.source, RevisionSource::Revert);
        assert_eq!(
            std::fs::read_to_string(d.kronbot_memory_dir(&b.id).join("MEMORY.md")).unwrap(),
            "first\n"
        );
        assert!(reverted.diff.contains("-third\n+first\n"));
        assert_eq!(r.list_memory_revisions(&b.id, 50).await.unwrap().len(), 4);
    }
    #[tokio::test]
    async fn over_budget_flagged_not_truncated() {
        let (_tmp, d, r, b) = setup().await;
        let content = "🦀".repeat(4001);
        let rev = r
            .write_memory_manual(&d, &b.id, &content)
            .await
            .unwrap()
            .unwrap();
        assert!(rev.over_budget);
        assert_eq!(
            std::fs::read_to_string(d.kronbot_memory_dir(&b.id).join("MEMORY.md")).unwrap(),
            content
        );
        assert!(r
            .write_memory_manual(&d, &b.id, &content)
            .await
            .unwrap()
            .is_none());
    }
    #[tokio::test]
    async fn deleted_memory_file_is_revision_and_recreated() {
        let (_tmp, d, r, b) = setup().await;
        let path = d.kronbot_memory_dir(&b.id).join("MEMORY.md");
        std::fs::write(&path, "durable\n").unwrap();
        let before = snapshot(&d, &b.id).unwrap();
        std::fs::remove_file(&path).unwrap();
        let rev = r
            .commit_memory_changes(&d, &b, &before, RevisionSource::Run, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(rev.after_hash, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        r.revert_memory(&d, &rev.id).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "durable\n");
        std::fs::remove_file(&path).unwrap();
        let before = snapshot(&d, &b.id).unwrap();
        std::fs::write(&path, "created").unwrap();
        let rev = r
            .commit_memory_changes(&d, &b, &before, RevisionSource::Run, None)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(rev.before_hash, None);
        assert_eq!(std::fs::read_to_string(&rev.snapshot_path).unwrap(), "");
        r.revert_memory(&d, &rev.id).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }
    #[tokio::test]
    async fn history_keeps_newest_30() {
        let (_tmp, d, _r, b) = setup().await;
        for n in 0..35 {
            prepend_history(&d, &b.id, &format!("run {n}")).unwrap();
        }
        let history =
            std::fs::read_to_string(d.kronbot_memory_dir(&b.id).join("HISTORY.md")).unwrap();
        let lines: Vec<_> = history.lines().collect();
        assert_eq!(lines.len(), 30);
        assert_eq!(lines[0], "run 34");
        assert_eq!(lines[29], "run 5");
    }
    #[test]
    fn unchanged_suspected_secret_still_warns() {
        let events = run_audit_events(
            "bot",
            "job",
            "run",
            &[],
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].action, "kronbot_memory_secret_suspect");
        assert_eq!(
            events[0].detail.as_ref().unwrap()["line_numbers"],
            serde_json::json!([1])
        );
        assert!(events[0].detail.as_ref().unwrap()["revision_id"].is_null());
    }

    #[test]
    fn looks_like_secret_hits() {
        for s in [
            format!("ghp_{}", "a1".repeat(18)),
            "AKIAIOSFODNN7EXAMPLE00".into(),
            "aB1+/=aB1+/=aB1+/=aB1+/=aB1+/=aB1+/=aB1+/=".into(),
            "-----BEGIN PRIVATE KEY-----".into(),
        ] {
            assert!(looks_like_secret(&s), "{s}");
        }
    }
    #[test]
    fn looks_like_secret_misses() {
        for s in [
            "prefers short posts",
            "https://example.com/a/b",
            &"a".repeat(40),
            "sk-short",
        ] {
            assert!(!looks_like_secret(s), "{s}");
        }
    }
}
