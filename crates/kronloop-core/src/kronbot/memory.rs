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
    #[sqlx(rename = "over_limit")]
    pub over_budget: bool,
    pub created_at: i64,
}

/// Memory files live in a directory the bot can write to during a run, so a
/// prompt-injected run could swap MEMORY.md for a symlink to e.g. ~/.bashrc.
/// Never follow one: a symlink is removed (the link, not its target) and the
/// file is treated as absent; any other non-regular file is an error.
fn neutralize(path: &Path) -> CoreResult<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            tracing::warn!("removing symlink planted at {}", path.display());
            std::fs::remove_file(path)?;
        }
        Ok(meta) if !meta.is_file() => {
            return Err(
                std::io::Error::other(format!("{} is not a regular file", path.display())).into(),
            );
        }
        _ => {}
    }
    Ok(())
}

/// Write via a fresh temp file and rename. The temp file has a random name and
/// is opened with create_new (O_EXCL) plus O_NOFOLLOW, so it can't be a planted
/// symlink, and rename() replaces the directory entry itself, never a link target.
/// That leaves no check-then-use gap even if the bot touches the dir concurrently.
fn safe_write(path: &Path, content: &str) -> CoreResult<()> {
    use std::io::Write as _;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.kronloop-tmp", uuid::Uuid::new_v4()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(result?)
}

/// Open for reading without following a final symlink and without blocking.
/// Unix: O_NOFOLLOW (a symlink yields ELOOP) | O_NONBLOCK (a planted FIFO can't
/// hang the open; it doesn't affect regular-file reads). The caller then rejects
/// any handle that isn't a regular file via fstat. Elsewhere there's no
/// O_NOFOLLOW, so neutralize() (remove links, reject non-files) runs first.
fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        neutralize(path).map_err(|e| std::io::Error::other(e.to_string()))?;
    }
    opts.open(path)
}

/// Current MEMORY.md content ("" when absent). Use this instead of reading the file directly.
pub fn read_memory(dirs: &Dirs, kronbot_id: &str) -> CoreResult<String> {
    Ok(read_optional(&dirs.kronbot_memory_dir(kronbot_id).join("MEMORY.md"))?.unwrap_or_default())
}

/// Current HISTORY.md content ("" when absent). Use this instead of reading the file directly.
pub fn read_history(dirs: &Dirs, kronbot_id: &str) -> CoreResult<String> {
    Ok(read_optional(&dirs.kronbot_memory_dir(kronbot_id).join("HISTORY.md"))?.unwrap_or_default())
}

fn read_optional(path: &Path) -> CoreResult<Option<String>> {
    use std::io::Read as _;
    match open_nofollow(path) {
        Ok(mut file) => {
            if !file.metadata()?.is_file() {
                return Err(std::io::Error::other(format!(
                    "{} is not a regular file",
                    path.display()
                ))
                .into());
            }
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            neutralize(path)?;
            Ok(None)
        }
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
        let result = sqlx::query("INSERT INTO kronbot_memory_revisions (id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,over_limit,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)")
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
        let snapshot_path = Path::new(&revision.snapshot_path);
        if !snapshot_path.starts_with(dirs.kronbot_snapshots_dir(&bot.id)) {
            return Err(std::io::Error::other(
                "revision snapshot is outside the Kronbot's snapshot dir",
            )
            .into());
        }
        let content = read_optional(snapshot_path)?.unwrap_or_default();
        let path = dirs.kronbot_memory_dir(&bot.id).join("MEMORY.md");
        let before = read_optional(&path)?;
        dirs.ensure_kronbot(&bot.id)?;
        safe_write(&path, &content)?;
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
        safe_write(&path, content)?;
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
        safe_write(path, content)?;
    } else {
        neutralize(path)?;
        if path.exists() {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub fn prepend_history(dirs: &Dirs, kronbot_id: &str, line: &str) -> CoreResult<()> {
    dirs.ensure_kronbot(kronbot_id)?;
    let path = dirs.kronbot_memory_dir(kronbot_id).join("HISTORY.md");
    let old = read_optional(&path)?.unwrap_or_default();
    let lines: Vec<_> = line.lines().chain(old.lines()).take(30).collect();
    safe_write(&path, &format!("{}\n", lines.join("\n")))?;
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

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_memory_is_never_followed() {
        let (tmp, d, repo, b) = setup().await;
        let outside = tmp.path().join("outside-secret.txt");
        std::fs::write(&outside, "do-not-touch\n").unwrap();
        let mem = d.kronbot_memory_dir(&b.id).join("MEMORY.md");
        let hist = d.kronbot_memory_dir(&b.id).join("HISTORY.md");
        for p in [&mem, &hist] {
            let _ = std::fs::remove_file(p);
            std::os::unix::fs::symlink(&outside, p).unwrap();
        }
        // Snapshot must not read through the link.
        let snap = snapshot(&d, &b.id).unwrap();
        assert_eq!(
            snap.files
                .get("MEMORY.md")
                .unwrap()
                .as_deref()
                .unwrap_or(""),
            ""
        );
        // Writes must replace the link, never write to its target.
        std::fs::remove_file(&mem).unwrap();
        std::os::unix::fs::symlink(&outside, &mem).unwrap();
        repo.write_memory_manual(&d, &b.id, "safe\n").await.unwrap();
        prepend_history(&d, &b.id, "line").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "do-not-touch\n");
        assert!(!std::fs::symlink_metadata(&mem)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(!std::fs::symlink_metadata(&hist)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(read_memory(&d, &b.id).unwrap(), "safe\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn planted_fifo_does_not_hang_or_read() {
        let (_tmp, d, _repo, b) = setup().await;
        let mem = d.kronbot_memory_dir(&b.id).join("MEMORY.md");
        let _ = std::fs::remove_file(&mem);
        let c = std::ffi::CString::new(mem.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let res = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            snapshot(&d, &b.id)
        })
        .await;
        let inner = res.expect("snapshot must not block on a FIFO");
        assert!(
            inner.is_err(),
            "a FIFO must be rejected as not a regular file"
        );
    }
}
