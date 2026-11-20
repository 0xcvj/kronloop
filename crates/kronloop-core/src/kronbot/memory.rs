use crate::{db::Repo, kronbot::Kronbot, paths::Dirs, CoreResult};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone)]
pub struct MemorySnapshot {
    pub files: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum RevisionSource {
    Run,
    Manual,
    Revert,
    Consolidation,
    Migration,
    ManualExternal,
    Chat,
    Task,
    TestRevert,
}

impl RevisionSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Manual => "manual",
            Self::Revert => "revert",
            Self::Consolidation => "consolidation",
            Self::Migration => "migration",
            Self::ManualExternal => "manual_external",
            Self::Chat => "chat",
            Self::Task => "task",
            Self::TestRevert => "test_revert",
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
    pub scope: String,
    pub author: String,
    pub rank: String,
    pub source_trust: String,
    #[sqlx(json)]
    pub suspect: Vec<String>,
    pub trust_cleared_at: Option<i64>,
    pub consolidation_id: Option<String>,
    pub entity_id: Option<String>,
    pub r#override: bool,
    pub orphaned: bool,
    pub purged_at: Option<i64>,
    pub over_limit: bool,
    pub created_at: i64,
}

pub struct NewRevision<'a> {
    pub bot: &'a Kronbot,
    pub file: &'a str,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
    pub source: RevisionSource,
    pub run_id: Option<&'a str>,
    pub author: &'a str,
    pub rank: &'a str,
    pub source_trust: &'a str,
    pub suspect: &'a [String],
    pub over_limit: bool,
    pub r#override: bool,
    pub orphaned: bool,
    pub consolidation_id: Option<&'a str>,
    pub entity_id: Option<&'a str>,
}

fn validate_relative_file(file: &str) -> CoreResult<()> {
    if file.is_empty()
        || !Path::new(file)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err(crate::CoreError::Validation {
            field: "file".into(),
            message: "must be a relative file path without traversal".into(),
        });
    }
    Ok(())
}

/// Memory files live in a directory the bot can write to during a run, so a
/// prompt-injected run could swap MEMORY.md for a symlink to e.g. ~/.bashrc.
/// Never follow one: a symlink is removed (the link, not its target) and the
/// file is treated as absent; any other non-regular file is an error.
pub(crate) fn neutralize(path: &Path) -> CoreResult<()> {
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
pub(crate) fn safe_write(path: &Path, content: &str) -> CoreResult<()> {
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
pub(crate) fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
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

pub(crate) fn read_optional(path: &Path) -> CoreResult<Option<String>> {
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
    pub(crate) async fn record_revision(
        &self,
        dirs: &Dirs,
        new: NewRevision<'_>,
    ) -> CoreResult<Revision> {
        self.record_revision_with_snapshot(dirs, new, None).await
    }

    /// `record_revision`, but with `object = Some(path)` the before-copy is
    /// an existing content-addressed object (layout 2, `objects/<sha256>`):
    /// no per-revision snapshot is written, and the shared object is never
    /// removed when the insert fails. `None` is the layout 1 behaviour.
    pub(crate) async fn record_revision_with_snapshot(
        &self,
        dirs: &Dirs,
        new: NewRevision<'_>,
        object: Option<std::path::PathBuf>,
    ) -> CoreResult<Revision> {
        validate_relative_file(new.file)?;
        let id = uuid::Uuid::now_v7().to_string();
        let owns_snapshot = object.is_none();
        let snapshot_path = match object {
            Some(path) => {
                if !path.starts_with(dirs.kronbot_snapshots_dir(&new.bot.id)) {
                    return Err(std::io::Error::other(
                        "revision object is outside the Kronbot's snapshot dir",
                    )
                    .into());
                }
                path
            }
            None => {
                let filename = Path::new(new.file).file_name().unwrap().to_string_lossy();
                let snapshot_path = dirs
                    .kronbot_snapshots_dir(&new.bot.id)
                    .join(format!("{id}-{filename}"));
                std::fs::create_dir_all(dirs.kronbot_snapshots_dir(&new.bot.id))?;
                #[cfg(test)]
                tests::before_snapshot_write(&snapshot_path);
                safe_write(&snapshot_path, new.before.unwrap_or(""))?;
                snapshot_path
            }
        };
        let diff = similar::TextDiff::from_lines(new.before.unwrap_or(""), new.after.unwrap_or(""))
            .unified_diff()
            .header("before", "after")
            .to_string();
        let revision = Revision {
            id,
            kronbot_id: new.bot.id.clone(),
            run_id: new.run_id.map(str::to_owned),
            source: new.source,
            file: new.file.into(),
            before_hash: new.before.map(hash),
            after_hash: new.after.map(hash),
            snapshot_path: snapshot_path.to_string_lossy().into_owned(),
            diff,
            scope: "bot".into(),
            author: new.author.into(),
            rank: new.rank.into(),
            source_trust: new.source_trust.into(),
            suspect: new.suspect.to_vec(),
            trust_cleared_at: None,
            consolidation_id: new.consolidation_id.map(str::to_owned),
            entity_id: new.entity_id.map(str::to_owned),
            r#override: new.r#override,
            orphaned: new.orphaned,
            purged_at: None,
            over_limit: new.over_limit,
            created_at: chrono::Utc::now().timestamp_millis(),
        };
        let result = sqlx::query("INSERT INTO kronbot_memory_revisions (id,kronbot_id,run_id,source,file,before_hash,after_hash,snapshot_path,diff,over_limit,created_at,scope,author,rank,source_trust,suspect,trust_cleared_at,consolidation_id,entity_id,\"override\",orphaned,purged_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&revision.id).bind(&revision.kronbot_id).bind(&revision.run_id).bind(new.source.as_str())
            .bind(&revision.file).bind(&revision.before_hash).bind(&revision.after_hash)
            .bind(&revision.snapshot_path).bind(&revision.diff).bind(revision.over_limit).bind(revision.created_at)
            .bind(&revision.scope).bind(&revision.author).bind(&revision.rank).bind(&revision.source_trust)
            .bind(sqlx::types::Json(&revision.suspect)).bind(revision.trust_cleared_at)
            .bind(&revision.consolidation_id).bind(&revision.entity_id).bind(revision.r#override)
            .bind(revision.orphaned).bind(revision.purged_at)
            .execute(&self.pool).await;
        if let Err(e) = result {
            if owns_snapshot {
                let _ = std::fs::remove_file(snapshot_path);
            }
            return Err(e.into());
        }
        Ok(revision)
    }

    async fn record_memory_revision(
        &self,
        dirs: &Dirs,
        bot: &Kronbot,
        before: Option<&str>,
        after: Option<&str>,
        source: RevisionSource,
        run_id: Option<&str>,
    ) -> CoreResult<Revision> {
        let owner = source == RevisionSource::Manual || source == RevisionSource::Revert;
        self.record_revision(
            dirs,
            NewRevision {
                bot,
                file: "MEMORY.md",
                before,
                after,
                source,
                run_id,
                author: if owner { "owner" } else { "bot" },
                rank: if owner { "owner" } else { "bot" },
                source_trust: if owner { "owner" } else { "exposed" },
                suspect: &[],
                over_limit: after.unwrap_or("").chars().count() as i64 > bot.memory_char_limit,
                r#override: false,
                orphaned: false,
                consolidation_id: None,
                entity_id: None,
            },
        )
        .await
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
        validate_relative_file(&revision.file)?;
        let root = dirs.kronbot_memory_dir(&bot.id);
        let path = root.join(&revision.file);
        let mut parent = path.parent();
        while let Some(dir) = parent.filter(|dir| *dir != root) {
            let meta = std::fs::symlink_metadata(dir)?;
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(
                    std::io::Error::other("memory parent is not a regular directory").into(),
                );
            }
            parent = dir.parent();
        }
        let before = read_optional(&path)?;
        dirs.ensure_kronbot(&bot.id)?;
        safe_write(&path, &content)?;
        // A confirmed revert is recorded even if the file already equals the target.
        match self
            .record_revision(
                dirs,
                NewRevision {
                    bot: &bot,
                    file: &revision.file,
                    before: before.as_deref(),
                    after: Some(&content),
                    source: RevisionSource::Revert,
                    run_id: None,
                    author: "owner",
                    rank: "owner",
                    source_trust: "owner",
                    suspect: &[],
                    over_limit: if bot.memory_layout == 1 {
                        content.chars().count() as i64 > bot.memory_char_limit
                    } else {
                        revision.over_limit
                    },
                    r#override: false,
                    orphaned: false,
                    consolidation_id: None,
                    entity_id: revision.entity_id.as_deref(),
                },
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
    let lower = line.to_ascii_lowercase();
    let hash_context = ["commit", "sha", "hash"]
        .iter()
        .any(|word| lower.contains(word));
    line.split_whitespace().any(|token| {
        let canonical_uuid = token.len() == 36
            && token.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        let contextual_hash = hash_context
            && [40, 64].contains(&token.len())
            && token.bytes().all(|b| b.is_ascii_hexdigit());
        if canonical_uuid || contextual_hash {
            return false;
        }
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
                "revision_id": revision.id, "over_budget": revision.over_limit }),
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

    type SnapshotWriteHook = Box<dyn FnOnce(&Path)>;
    std::thread_local! {
        static SNAPSHOT_WRITE_HOOK: std::cell::RefCell<Option<SnapshotWriteHook>> =
            const { std::cell::RefCell::new(None) };
    }

    // record_revision calls this before its first await, on the fixture's thread.
    pub(super) fn before_snapshot_write(path: &Path) {
        let hook = SNAPSHOT_WRITE_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(hook) = hook {
            hook(path);
        }
    }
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
    #[test]
    fn uuid_and_commit_hash_are_not_secrets() {
        let uuid = "019ad60f-4c21-7abc-8def-0123456789ab";
        let sha = "8cd75659877bba3c60699aa30599276cfe17406d";
        let sha256 = format!("{sha}{}", "ab12".repeat(6));
        for line in [
            uuid.to_owned(),
            uuid.to_uppercase(),
            format!("commit {sha}"),
            format!("SHA {sha256}"),
            format!("HASH {sha}"),
        ] {
            assert!(!looks_like_secret(&line), "{line}");
        }
        for line in [
            sha.to_owned(),
            sha256.clone(),
            uuid.replace('-', ""),
            format!("{uuid}extra"),
            format!("commit ghp_{sha}"),
            format!("hash {sha256}z"),
            format!("commit sk-{}", "a1".repeat(20)),
        ] {
            assert!(looks_like_secret(&line), "{line}");
        }
    }

    #[tokio::test]
    async fn layout1_revision_roundtrip_unchanged() {
        let (_tmp, d, r, b) = setup().await;
        let original = "# Memory\r\n\r\nCafé 🦀\nno final newline";
        r.write_memory_manual(&d, &b.id, original).await.unwrap();
        let rev = r
            .write_memory_manual(&d, &b.id, "changed\n")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rev.file, "MEMORY.md");
        assert_eq!(
            std::fs::read(&rev.snapshot_path).unwrap(),
            original.as_bytes()
        );
        let reverted = r.revert_memory(&d, &rev.id).await.unwrap();
        assert_eq!(reverted.file, "MEMORY.md");
        assert_eq!(
            read_memory(&d, &b.id).unwrap().as_bytes(),
            original.as_bytes()
        );
        let stored = serde_json::to_value(r.get_memory_revision(&rev.id).await.unwrap()).unwrap();
        assert_eq!(stored["scope"], "bot");
        assert_eq!(stored["author"], "owner");
        assert_eq!(stored["rank"], "owner");
        assert_eq!(stored["source_trust"], "owner");
        assert_eq!(stored["over_limit"], false);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn snapshot_and_agent_md_written_with_safe_write() {
        let (tmp, d, r, b) = setup().await;
        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, "untouched").unwrap();
        let planted_path = std::rc::Rc::new(std::cell::RefCell::new(None));
        let observed_path = planted_path.clone();
        let symlink_target = outside.clone();
        SNAPSHOT_WRITE_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move |path| {
                std::os::unix::fs::symlink(&symlink_target, path).unwrap();
                *observed_path.borrow_mut() = Some(path.to_path_buf());
            }));
        });
        let before = "snapshot before text\r\n🦀";
        let revision = r
            .record_revision(
                &d,
                NewRevision {
                    bot: &b,
                    file: "MEMORY.md",
                    before: Some(before),
                    after: Some("after"),
                    source: RevisionSource::Manual,
                    run_id: None,
                    author: "owner",
                    rank: "owner",
                    source_trust: "owner",
                    suspect: &[],
                    over_limit: false,
                    r#override: false,
                    orphaned: false,
                    consolidation_id: None,
                    entity_id: None,
                },
            )
            .await
            .unwrap();
        let snapshot_path = planted_path
            .borrow()
            .clone()
            .expect("snapshot hook must run");
        assert_eq!(Path::new(&revision.snapshot_path), snapshot_path);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "untouched");
        assert!(!std::fs::symlink_metadata(&snapshot_path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&snapshot_path).unwrap(), before.as_bytes());
        let agent_path = d.kronbot_agent_path(&b.id);
        std::fs::remove_file(&agent_path).unwrap();
        std::os::unix::fs::symlink(&outside, &agent_path).unwrap();
        crate::kronbot::agent::write_agent_file(&d, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "untouched");
        assert!(!std::fs::symlink_metadata(&agent_path)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[tokio::test]
    async fn any_file_revision_metadata_roundtrips_and_reverts() {
        let (_tmp, d, r, b) = setup().await;
        let file = "projects/café.md";
        let path = d.kronbot_memory_dir(&b.id).join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "after").unwrap();
        let suspect = vec!["override".to_owned(), "new-host".to_owned()];
        for source in [
            RevisionSource::Consolidation,
            RevisionSource::Migration,
            RevisionSource::ManualExternal,
            RevisionSource::Chat,
            RevisionSource::Task,
            RevisionSource::TestRevert,
        ] {
            let revision = r
                .record_revision(
                    &d,
                    NewRevision {
                        bot: &b,
                        file,
                        before: Some("before\r\n🦀"),
                        after: Some("after"),
                        source,
                        run_id: None,
                        author: "sleep",
                        rank: "owner",
                        source_trust: "external",
                        suspect: &suspect,
                        over_limit: true,
                        r#override: true,
                        orphaned: true,
                        consolidation_id: Some("sleep-id"),
                        entity_id: Some("prj-cafe-ab12"),
                    },
                )
                .await
                .unwrap();
            let stored = r.get_memory_revision(&revision.id).await.unwrap();
            assert_eq!(
                serde_json::to_value(&stored).unwrap(),
                serde_json::to_value(&revision).unwrap()
            );
            assert_eq!(stored.source, source);
            assert_eq!(stored.scope, "bot");
            assert_eq!(stored.suspect, suspect);
            assert_eq!(stored.trust_cleared_at, None);
            assert_eq!(stored.purged_at, None);
            assert!(stored.over_limit && stored.r#override && stored.orphaned);
            assert_eq!(stored.consolidation_id.as_deref(), Some("sleep-id"));
            assert_eq!(stored.entity_id.as_deref(), Some("prj-cafe-ab12"));
            r.revert_memory(&d, &revision.id).await.unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\r\n🦀");
        }
        for file in ["../outside.md", "/tmp/outside.md", "", "a/../../outside.md"] {
            assert!(
                r.record_revision(
                    &d,
                    NewRevision {
                        bot: &b,
                        file,
                        before: None,
                        after: None,
                        source: RevisionSource::Run,
                        run_id: None,
                        author: "bot",
                        rank: "bot",
                        source_trust: "exposed",
                        suspect: &[],
                        over_limit: false,
                        r#override: false,
                        orphaned: false,
                        consolidation_id: None,
                        entity_id: None,
                    }
                )
                .await
                .is_err(),
                "{file}"
            );
        }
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
        assert!(rev.over_limit);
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
