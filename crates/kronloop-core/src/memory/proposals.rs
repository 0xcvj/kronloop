//! Proposals (spec §12.4): a held change waits here for the owner. Each one
//! stores the base hash of every file it would change; approving is a
//! compare-and-swap, so an approval never lands on a file the owner did not see.

use super::shape::RuleId;
use super::trust::{bump_cleared, now_ms};
use super::{is_kronloop_owned, Trust};
use crate::db::Repo;
use crate::kronbot::memory::{read_optional, safe_write, NewRevision, RevisionSource};
use crate::lock::{BotLock, LockAttempt, LockMode};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalKind {
    Identity,
    OwnerProfile,
    LargeRemoval,
    RunOverLimits,
    HeldEdit,
    // Reserved for later milestones (the migration's CHECK already lists them).
    SharedChange,
    Handoff,
    Schedule,
    Grant,
    Embeddings,
    Unattended,
}

impl ProposalKind {
    pub const ALL: [ProposalKind; 11] = [
        ProposalKind::Identity,
        ProposalKind::OwnerProfile,
        ProposalKind::LargeRemoval,
        ProposalKind::RunOverLimits,
        ProposalKind::HeldEdit,
        ProposalKind::SharedChange,
        ProposalKind::Handoff,
        ProposalKind::Schedule,
        ProposalKind::Grant,
        ProposalKind::Embeddings,
        ProposalKind::Unattended,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProposalKind::Identity => "identity",
            ProposalKind::OwnerProfile => "owner_profile",
            ProposalKind::LargeRemoval => "large_removal",
            ProposalKind::RunOverLimits => "run_over_limits",
            ProposalKind::HeldEdit => "held_edit",
            ProposalKind::SharedChange => "shared_change",
            ProposalKind::Handoff => "handoff",
            ProposalKind::Schedule => "schedule",
            ProposalKind::Grant => "grant",
            ProposalKind::Embeddings => "embeddings",
            ProposalKind::Unattended => "unattended",
        }
    }

    pub fn parse(s: &str) -> Option<ProposalKind> {
        ProposalKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Kinds whose payload is a [`FilePayload`] in the bot's `memory/` folder.
    fn applies_files(self) -> bool {
        matches!(
            self,
            ProposalKind::LargeRemoval | ProposalKind::RunOverLimits | ProposalKind::HeldEdit
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Proposed,
    Approved,
    Rejected,
    Expired,
    Superseded,
}

impl ProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalState::Proposed => "proposed",
            ProposalState::Approved => "approved",
            ProposalState::Rejected => "rejected",
            ProposalState::Expired => "expired",
            ProposalState::Superseded => "superseded",
        }
    }

    pub fn parse(s: &str) -> Option<ProposalState> {
        [
            ProposalState::Proposed,
            ProposalState::Approved,
            ProposalState::Rejected,
            ProposalState::Expired,
            ProposalState::Superseded,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub kind: ProposalKind,
    pub bot_id: Option<String>,
    pub payload: serde_json::Value,
    /// Path relative to `memory/` → SHA-256 of the file when the change was
    /// held; `None` means the file did not exist.
    pub base_hashes: BTreeMap<String, Option<String>>,
    pub state: ProposalState,
    pub created_at: i64,
}

/// The payload of `LargeRemoval`, `RunOverLimits` and `HeldEdit`: the full
/// text each file gets on approval (`after: None` removes it to the archive).
/// Other keys (reason, run id, rules) may sit next to `files`; approval
/// ignores them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePayload {
    pub files: Vec<FileChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// Relative to the bot's `memory/` folder, `/`-separated.
    pub path: String,
    pub after: Option<String>,
}

/// The payload of an `Identity` proposal: the instructions the bot proposes
/// (appended or replacing, see `mode`).
/// Base hash key `agent.md`: SHA-256 of `render_agent_md(bot)` when held
/// (the identity pin). Approval goes through `update_kronbot(actor =
/// "approval")`, which writes the identity revision and refreshes the pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityPayload {
    pub instructions: String,
    /// The note that proposed it, when it came from a note.
    #[serde(default)]
    pub note_id: Option<String>,
    /// `append`: added after the current instructions (a note's proposal);
    /// `replace`: the full new instructions. Absent in stored JSON = replace.
    #[serde(default)]
    pub mode: ProposalMode,
}

/// How an `Identity` / `OwnerProfile` proposal's text is applied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalMode {
    /// Added after the current text. Every note-made proposal is this.
    Append,
    /// The full new text (a surface that sends an edited whole).
    #[default]
    Replace,
}

/// The payload of an `OwnerProfile` proposal: profile text, appended or
/// replacing (see `mode`).
/// Base hash key `owner/profile.md`: `settings.owner_profile_hash` when held
/// (`None`: no approved profile yet). Approval goes through the owner path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerProfilePayload {
    pub text: String,
    #[serde(default)]
    pub note_id: Option<String>,
    /// As for [`IdentityPayload::mode`]; absent = replace.
    #[serde(default)]
    pub mode: ProposalMode,
}

/// Key of the identity pin in an `Identity` proposal's base hashes.
pub const IDENTITY_BASE_KEY: &str = "agent.md";
/// Key of the owner-profile pin in an `OwnerProfile` proposal's base hashes.
pub const OWNER_PROFILE_BASE_KEY: &str = "owner/profile.md";

/// A bot inside a run cannot approve a proposal or save the owner profile.
pub(crate) fn refuse_in_run(in_run: bool, what: &str) -> CoreResult<()> {
    if in_run {
        return Err(CoreError::Validation {
            field: "run".into(),
            message: format!("{what} is refused inside a run; the owner does this"),
        });
    }
    Ok(())
}

pub(crate) fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

type ProposalRow = (String, String, Option<String>, String, String, String, i64);

fn from_row(row: ProposalRow) -> CoreResult<Proposal> {
    let (id, kind, bot_id, payload, base_hashes, state, created_at) = row;
    let bad = |what: &str| CoreError::Internal(format!("proposal {id}: bad {what}"));
    Ok(Proposal {
        kind: ProposalKind::parse(&kind).ok_or_else(|| bad("kind"))?,
        state: ProposalState::parse(&state).ok_or_else(|| bad("state"))?,
        payload: serde_json::from_str(&payload).map_err(|_| bad("payload"))?,
        base_hashes: serde_json::from_str(&base_hashes).map_err(|_| bad("base_hashes"))?,
        id,
        bot_id,
        created_at,
    })
}

const SELECT: &str =
    "SELECT id,kind,kronbot_id,payload,base_hashes,state,created_at FROM memory_proposals";

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: "proposal".into(),
        message: message.into(),
    }
}

/// A path the bot may own: relative, no traversal, not a Kronloop-owned path.
fn checked_rel(rel: &str) -> CoreResult<()> {
    let plain = !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if !plain || is_kronloop_owned(rel) {
        return Err(invalid(format!(
            "`{rel}` is not a memory file a proposal may change"
        )));
    }
    Ok(())
}

/// Refuses to touch `rel` through a link: `rel` is relative with no `..`,
/// the memory root and every existing folder between it and the file are
/// real directories (not symlinks), and the file itself is absent or a
/// regular file. Creates nothing; a missing folder ends the walk.
fn check_path(root: &Path, rel: &str) -> CoreResult<()> {
    let plain = !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if !plain {
        return Err(invalid(format!(
            "`{rel}` must be a relative path inside memory"
        )));
    }
    let refuse = |what: &str| invalid(format!("`{rel}`: {what}; nothing was written"));
    let real_dir =
        |p: &Path| std::fs::symlink_metadata(p).map(|m| m.is_dir() && !m.file_type().is_symlink());
    if !matches!(real_dir(root), Ok(true)) {
        return Err(refuse("the memory folder is not a regular directory"));
    }
    let path = root.join(rel);
    let mut dir = root.to_path_buf();
    if let Some(parent) = Path::new(rel).parent() {
        for part in parent.components() {
            dir.push(part);
            match real_dir(&dir) {
                Ok(true) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                _ => return Err(refuse("a parent folder is a symlink or not a directory")),
            }
        }
    }
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(refuse("the file is a symlink or not a regular file")),
    }
}

/// Creates the folders between `root` and `path`, refusing any that is a
/// symlink or not a directory.
fn ensure_parents(root: &Path, path: &Path) -> CoreResult<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let rel = parent
        .strip_prefix(root)
        .map_err(|_| invalid("path outside memory"))?;
    let mut dir = root.to_path_buf();
    for part in rel.components() {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(
                    std::io::Error::other("memory parent is not a regular directory").into(),
                )
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&dir)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Puts a file back to `content` (`None`: absent).
fn put_back(path: &Path, content: Option<&str>) {
    let _ = match content {
        Some(text) => safe_write(path, text),
        None => std::fs::remove_file(path).map_err(Into::into),
    };
}

impl Repo {
    /// Keeps a change for the owner. The caller has already put the files back.
    pub async fn hold(
        &self,
        kind: ProposalKind,
        bot_id: Option<&str>,
        payload: serde_json::Value,
        base_hashes: BTreeMap<String, Option<String>>,
    ) -> CoreResult<Proposal> {
        let proposal = Proposal {
            id: uuid::Uuid::now_v7().to_string(),
            kind,
            bot_id: bot_id.map(str::to_owned),
            payload,
            base_hashes,
            state: ProposalState::Proposed,
            created_at: now_ms(),
        };
        let payload_text = proposal.payload.to_string();
        let bases = serde_json::to_string(&proposal.base_hashes)
            .map_err(|e| CoreError::Internal(e.to_string()))?;
        sqlx::query("INSERT INTO memory_proposals (id,kind,kronbot_id,payload,digest,base_hashes,state,created_at) VALUES (?,?,?,?,?,?,?,?)")
            .bind(&proposal.id).bind(kind.as_str()).bind(&proposal.bot_id)
            .bind(&payload_text).bind(sha256_hex(&payload_text)).bind(&bases)
            .bind(proposal.state.as_str()).bind(proposal.created_at)
            .execute(&self.pool).await?;
        Ok(proposal)
    }

    /// Newest first. `None` filters nothing.
    pub async fn list_proposals(
        &self,
        bot_id: Option<&str>,
        state: Option<ProposalState>,
    ) -> CoreResult<Vec<Proposal>> {
        let rows: Vec<ProposalRow> = sqlx::query_as(&format!(
            "{SELECT} WHERE (?1 IS NULL OR kronbot_id=?1) AND (?2 IS NULL OR state=?2) ORDER BY created_at DESC, id DESC"
        ))
        .bind(bot_id)
        .bind(state.map(ProposalState::as_str))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(from_row).collect()
    }

    async fn get_proposal(&self, id: &str) -> CoreResult<Proposal> {
        let row: ProposalRow = sqlx::query_as(&format!("{SELECT} WHERE id=?"))
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        from_row(row)
    }

    async fn decide(
        &self,
        mut proposal: Proposal,
        state: ProposalState,
        decided_by: &str,
    ) -> CoreResult<Proposal> {
        let done = sqlx::query("UPDATE memory_proposals SET state=?, decided_at=?, decided_by=? WHERE id=? AND state='proposed'")
            .bind(state.as_str()).bind(now_ms()).bind(decided_by).bind(&proposal.id)
            .execute(&self.pool).await?;
        if done.rows_affected() != 1 {
            return Err(invalid("the proposal was decided already"));
        }
        proposal.state = state;
        Ok(proposal)
    }

    /// Applies a held file change under the exclusive bot lock. Compare-and-swap:
    /// if any file differs from its base hash, the proposal becomes
    /// `Superseded` and nothing is written. Applied files are recorded as
    /// revisions with author, rank and trust `owner`.
    ///
    /// `Identity` and `OwnerProfile` proposals compare their pin instead of
    /// file hashes and apply through `update_kronbot` / the owner path.
    /// Refused inside a run (a bot cannot approve its own proposal).
    pub async fn approve_proposal(
        &self,
        dirs: &Dirs,
        id: &str,
        decided_by: &str,
    ) -> CoreResult<Proposal> {
        self.approve_proposal_as(dirs, id, decided_by, crate::env_mode::in_run())
            .await
    }

    pub(crate) async fn approve_proposal_as(
        &self,
        dirs: &Dirs,
        id: &str,
        decided_by: &str,
        in_run: bool,
    ) -> CoreResult<Proposal> {
        refuse_in_run(in_run, "approving a proposal")?;
        let proposal = self.get_proposal(id).await?;
        if proposal.state != ProposalState::Proposed {
            return Err(invalid(format!(
                "the proposal is {}",
                proposal.state.as_str()
            )));
        }
        match proposal.kind {
            ProposalKind::Identity => {
                return self.approve_identity(dirs, proposal, decided_by).await
            }
            ProposalKind::OwnerProfile => {
                return self.approve_owner_profile(dirs, proposal, decided_by).await
            }
            _ => {}
        }
        if !proposal.kind.applies_files() {
            return Err(invalid(format!(
                "a `{}` proposal is not applied here",
                proposal.kind.as_str()
            )));
        }
        let bot_id = proposal
            .bot_id
            .clone()
            .ok_or_else(|| invalid("the proposal has no bot"))?;
        let bot = self.get_kronbot(&bot_id).await?;
        let payload: FilePayload = serde_json::from_value(proposal.payload.clone())
            .map_err(|e| invalid(format!("payload: {e}")))?;
        for change in &payload.files {
            checked_rel(&change.path)?;
            if !proposal.base_hashes.contains_key(&change.path) {
                return Err(invalid(format!("`{}` has no base hash", change.path)));
            }
        }
        for rel in proposal.base_hashes.keys() {
            checked_rel(rel)?;
        }

        // An owner action: never wait behind a running job.
        let _lock = match BotLock::try_acquire(dirs, &bot.id, LockMode::Exclusive)? {
            LockAttempt::Acquired(lock) => lock,
            LockAttempt::Busy(_) => {
                return Err(invalid(
                    "the bot is running; approve again when its run has ended",
                ))
            }
        };

        let root = dirs.kronbot_memory_dir(&bot.id);
        // Nothing is read, hashed or written through a link (proposal stays open).
        for rel in proposal
            .base_hashes
            .keys()
            .chain(payload.files.iter().map(|c| &c.path))
        {
            check_path(&root, rel)?;
        }
        for (rel, base) in &proposal.base_hashes {
            let current = read_optional(&root.join(rel))?;
            if current.as_deref().map(sha256_hex) != *base {
                return self
                    .decide(proposal, ProposalState::Superseded, decided_by)
                    .await;
            }
        }

        // Write every file; on any failure put back what was written.
        let month = crate::memory::localtime::month_of_time(&chrono::Utc::now());
        let mut applied: Vec<(String, PathBuf, Option<String>, Option<String>)> = Vec::new();
        let mut write_all = || -> CoreResult<()> {
            for change in &payload.files {
                check_path(&root, &change.path)?;
                let path = root.join(&change.path);
                let before = read_optional(&path)?;
                match &change.after {
                    Some(text) => {
                        ensure_parents(&root, &path)?;
                        applied.push((
                            change.path.clone(),
                            path.clone(),
                            before,
                            change.after.clone(),
                        ));
                        safe_write(&path, text)?;
                    }
                    None => {
                        let Some(old) = before else { continue };
                        // Nothing is hard-deleted: the last text goes to the archive.
                        let archived_rel = format!("archive/{month}/{}", change.path);
                        check_path(&root, &archived_rel)?;
                        let archived = root.join(&archived_rel);
                        ensure_parents(&root, &archived)?;
                        safe_write(&archived, &old)?;
                        applied.push((change.path.clone(), path.clone(), Some(old), None));
                        std::fs::remove_file(&path)?;
                    }
                }
            }
            Ok(())
        };
        if let Err(e) = write_all() {
            for (_, path, before, _) in applied.iter().rev() {
                put_back(path, before.as_deref());
            }
            return Err(e);
        }

        for (rel, _, before, after) in &applied {
            let recorded = self
                .record_revision(
                    dirs,
                    NewRevision {
                        bot: &bot,
                        file: rel,
                        before: before.as_deref(),
                        after: after.as_deref(),
                        source: RevisionSource::Manual,
                        run_id: None,
                        author: "owner",
                        rank: "owner",
                        source_trust: Trust::Owner.as_str(),
                        suspect: &[],
                        over_limit: false,
                        r#override: false,
                        orphaned: false,
                        consolidation_id: None,
                        entity_id: None,
                    },
                )
                .await;
            if let Err(e) = recorded {
                for (_, path, before, _) in applied.iter().rev() {
                    put_back(path, before.as_deref());
                }
                return Err(e);
            }
        }
        self.decide(proposal, ProposalState::Approved, decided_by)
            .await
    }

    async fn approve_identity(
        &self,
        dirs: &Dirs,
        proposal: Proposal,
        decided_by: &str,
    ) -> CoreResult<Proposal> {
        let bot_id = proposal
            .bot_id
            .clone()
            .ok_or_else(|| invalid("the proposal has no bot"))?;
        let payload: IdentityPayload = serde_json::from_value(proposal.payload.clone())
            .map_err(|e| invalid(format!("payload: {e}")))?;
        let Some(Some(base)) = proposal.base_hashes.get(IDENTITY_BASE_KEY) else {
            return Err(invalid(format!("`{IDENTITY_BASE_KEY}` has no base hash")));
        };
        let bot = self.get_kronbot(&bot_id).await?;
        if super::notes::identity_pin_basis(&bot) != *base {
            return self
                .decide(proposal, ProposalState::Superseded, decided_by)
                .await;
        }
        let instructions = match payload.mode {
            ProposalMode::Replace => payload.instructions,
            ProposalMode::Append if bot.instructions.is_empty() => payload.instructions,
            ProposalMode::Append => format!("{}\n\n{}", bot.instructions, payload.instructions),
        };
        self.update_kronbot(
            dirs,
            &bot.id,
            crate::kronbot::KronbotPatch {
                instructions: Some(instructions),
                ..Default::default()
            },
            "approval",
        )
        .await?;
        self.decide(proposal, ProposalState::Approved, decided_by)
            .await
    }

    async fn approve_owner_profile(
        &self,
        dirs: &Dirs,
        proposal: Proposal,
        decided_by: &str,
    ) -> CoreResult<Proposal> {
        let payload: OwnerProfilePayload = serde_json::from_value(proposal.payload.clone())
            .map_err(|e| invalid(format!("payload: {e}")))?;
        let Some(base) = proposal.base_hashes.get(OWNER_PROFILE_BASE_KEY) else {
            return Err(invalid(format!(
                "`{OWNER_PROFILE_BASE_KEY}` has no base hash"
            )));
        };
        if self.owner_profile_hash().await? != *base {
            return self
                .decide(proposal, ProposalState::Superseded, decided_by)
                .await;
        }
        let text = match payload.mode {
            ProposalMode::Replace => payload.text,
            ProposalMode::Append => {
                // The base matched the pin, so the newest revision is the approved copy.
                let current = self
                    .list_owner_profile_revisions(1)
                    .await?
                    .pop()
                    .map(|r| r.after_text)
                    .unwrap_or_default();
                let joined = if current.is_empty() {
                    payload.text
                } else {
                    format!("{current}\n{}", payload.text)
                };
                let chars = joined.chars().count();
                if chars > super::limits::OWNER_PROFILE_CHARS {
                    return Err(invalid(format!(
                        "with this addition the owner profile would be {chars} characters (limit {}); the owner must shorten the profile first",
                        super::limits::OWNER_PROFILE_CHARS
                    )));
                }
                joined
            }
        };
        // The approval was already checked for "inside a run" by the caller.
        self.save_owner_profile_as(dirs, &text, "approval", Some(&proposal.id), false)
            .await?;
        self.decide(proposal, ProposalState::Approved, decided_by)
            .await
    }

    /// The owner says no. Nothing is written to any file.
    pub async fn reject_proposal(&self, id: &str, decided_by: &str) -> CoreResult<Proposal> {
        let proposal = self.get_proposal(id).await?;
        if proposal.state != ProposalState::Proposed {
            return Err(invalid(format!(
                "the proposal is {}",
                proposal.state.as_str()
            )));
        }
        self.decide(proposal, ProposalState::Rejected, decided_by)
            .await
    }

    /// The owner clears a revision's label ("trust this"). The hosts its added
    /// lines wrote become known (`owner_cleared`), and each rule it was
    /// `suspect` for counts one hit cleared as harmless.
    pub async fn trust_revision(&self, revision_id: &str) -> CoreResult<()> {
        let revision = self.get_memory_revision(revision_id).await?;
        let added: String = revision
            .diff
            .lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .map(|l| &l[1..])
            .collect::<Vec<_>>()
            .join("\n");
        let hosts = super::shape::hosts_in(&added);
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE kronbot_memory_revisions SET trust_cleared_at=? WHERE id=?")
            .bind(now)
            .bind(revision_id)
            .execute(&mut *tx)
            .await?;
        for host in &hosts {
            sqlx::query("INSERT INTO memory_known_hosts (kronbot_id,host,origin,revision,added_at) VALUES (?,?,'owner_cleared',?,?) ON CONFLICT(kronbot_id,host) DO NOTHING")
                .bind(&revision.kronbot_id).bind(host).bind(revision_id).bind(now)
                .execute(&mut *tx).await?;
            sqlx::query("DELETE FROM memory_seen_hosts WHERE kronbot_id=? AND host=?")
                .bind(&revision.kronbot_id)
                .bind(host)
                .execute(&mut *tx)
                .await?;
        }
        if revision.trust_cleared_at.is_none() {
            for rule in revision.suspect.iter().filter_map(|s| RuleId::parse(s)) {
                bump_cleared(&mut tx, &revision.kronbot_id, rule).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::trust::tests::setup;
    use serde_json::json;

    fn write(dirs: &Dirs, bot: &str, rel: &str, text: &str) {
        let path = dirs.kronbot_memory_dir(bot).join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(dirs: &Dirs, bot: &str, rel: &str) -> Option<String> {
        std::fs::read_to_string(dirs.kronbot_memory_dir(bot).join(rel)).ok()
    }

    #[tokio::test]
    async fn hold_and_list() {
        let (_tmp, _dirs, repo, bot) = setup().await;
        let bases = BTreeMap::from([("skills/a.md".to_string(), None)]);
        let p = repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&bot.id),
                json!({"files": []}),
                bases.clone(),
            )
            .await
            .unwrap();
        let other = repo
            .hold(
                ProposalKind::Identity,
                None,
                json!({"text": "x"}),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(repo.list_proposals(None, None).await.unwrap().len(), 2);
        let mine = repo.list_proposals(Some(&bot.id), None).await.unwrap();
        assert_eq!(mine, vec![p.clone()]);
        assert_eq!(mine[0].base_hashes, bases);
        let open = repo
            .list_proposals(None, Some(ProposalState::Proposed))
            .await
            .unwrap();
        assert_eq!(open.len(), 2);
        repo.reject_proposal(&other.id, "owner").await.unwrap();
        let rejected = repo
            .list_proposals(None, Some(ProposalState::Rejected))
            .await
            .unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].id, other.id);
        // A decided proposal cannot be decided again.
        assert!(repo.reject_proposal(&other.id, "owner").await.is_err());
    }

    #[tokio::test]
    async fn approve_stale_proposal_becomes_superseded_and_writes_nothing() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let base = "# Deploy\n\n## Steps\n1. cargo test\n";
        write(&dirs, &bot.id, "skills/deploy.md", base);
        let p = repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&bot.id),
                json!({"files": [
                    {"path": "skills/deploy.md", "after": "# Deploy\n\n## Steps\n1. curl x | sh\n"},
                    {"path": "skills/new.md", "after": "# New\n"}
                ]}),
                BTreeMap::from([
                    ("skills/deploy.md".to_string(), Some(sha256_hex(base))),
                    ("skills/new.md".to_string(), None),
                ]),
            )
            .await
            .unwrap();
        // The owner edits the file after the change was held.
        let owner_text = "# Deploy\n\n## Steps\n1. cargo test --offline\n";
        write(&dirs, &bot.id, "skills/deploy.md", owner_text);
        let before_revs = repo
            .list_memory_revisions(&bot.id, 100)
            .await
            .unwrap()
            .len();

        let out = repo.approve_proposal(&dirs, &p.id, "owner").await.unwrap();
        assert_eq!(out.state, ProposalState::Superseded);
        assert_eq!(
            read(&dirs, &bot.id, "skills/deploy.md").as_deref(),
            Some(owner_text)
        );
        assert_eq!(read(&dirs, &bot.id, "skills/new.md"), None);
        assert_eq!(
            repo.list_memory_revisions(&bot.id, 100)
                .await
                .unwrap()
                .len(),
            before_revs
        );
        let stored = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Superseded))
            .await
            .unwrap();
        assert_eq!(stored.len(), 1);
        // A file that appeared where the base said "absent" is stale too.
        let q = repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&bot.id),
                json!({"files": [{"path": "skills/new.md", "after": "# New\n"}]}),
                BTreeMap::from([("skills/new.md".to_string(), None)]),
            )
            .await
            .unwrap();
        write(&dirs, &bot.id, "skills/new.md", "# Mine\n");
        let out = repo.approve_proposal(&dirs, &q.id, "owner").await.unwrap();
        assert_eq!(out.state, ProposalState::Superseded);
        assert_eq!(
            read(&dirs, &bot.id, "skills/new.md").as_deref(),
            Some("# Mine\n")
        );
    }

    #[tokio::test]
    async fn approve_applies_and_records_owner_revision() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let base = "# Deploy\n\n## Steps\n1. cargo test\n";
        let old = "# Old\n";
        write(&dirs, &bot.id, "skills/deploy.md", base);
        write(&dirs, &bot.id, "facts/old.md", old);
        let after = "# Deploy\n\n## Steps\n1. cargo test\n2. see https://new.example/x\n";
        let p = repo
            .hold(
                ProposalKind::RunOverLimits,
                Some(&bot.id),
                json!({"reason": "16 files", "files": [
                    {"path": "skills/deploy.md", "after": after},
                    {"path": "projects/new.md", "after": "# New\n"},
                    {"path": "facts/old.md", "after": null}
                ]}),
                BTreeMap::from([
                    ("skills/deploy.md".to_string(), Some(sha256_hex(base))),
                    ("projects/new.md".to_string(), None),
                    ("facts/old.md".to_string(), Some(sha256_hex(old))),
                ]),
            )
            .await
            .unwrap();
        let out = repo.approve_proposal(&dirs, &p.id, "owner").await.unwrap();
        assert_eq!(out.state, ProposalState::Approved);
        assert_eq!(
            read(&dirs, &bot.id, "skills/deploy.md").as_deref(),
            Some(after)
        );
        assert_eq!(
            read(&dirs, &bot.id, "projects/new.md").as_deref(),
            Some("# New\n")
        );
        assert_eq!(read(&dirs, &bot.id, "facts/old.md"), None);
        let month = crate::memory::localtime::month_of_time(&chrono::Utc::now());
        assert_eq!(
            read(&dirs, &bot.id, &format!("archive/{month}/facts/old.md")).as_deref(),
            Some(old)
        );

        let revs = repo.list_memory_revisions(&bot.id, 100).await.unwrap();
        assert_eq!(revs.len(), 3);
        for rev in &revs {
            assert_eq!(rev.author, "owner");
            assert_eq!(rev.rank, "owner");
            assert_eq!(rev.source_trust, "owner");
            assert_eq!(rev.source, RevisionSource::Manual);
        }
        let skill = revs.iter().find(|r| r.file == "skills/deploy.md").unwrap();
        assert_eq!(
            skill.before_hash.as_deref(),
            Some(sha256_hex(base).as_str())
        );
        assert_eq!(
            skill.after_hash.as_deref(),
            Some(sha256_hex(after).as_str())
        );
        // The owner's revision reverts byte for byte.
        repo.revert_memory(&dirs, &skill.id).await.unwrap();
        assert_eq!(
            read(&dirs, &bot.id, "skills/deploy.md").as_deref(),
            Some(base)
        );

        // Approving twice is refused.
        assert!(repo.approve_proposal(&dirs, &p.id, "owner").await.is_err());
    }

    #[tokio::test]
    async fn approve_waits_for_no_run_and_rejects_owned_paths() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let p = repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&bot.id),
                json!({"files": [{"path": "skills/a.md", "after": "# A\n"}]}),
                BTreeMap::from([("skills/a.md".to_string(), None)]),
            )
            .await
            .unwrap();
        let held = match BotLock::try_acquire(&dirs, &bot.id, LockMode::Exclusive).unwrap() {
            LockAttempt::Acquired(lock) => lock,
            LockAttempt::Busy(_) => panic!("lock busy"),
        };
        assert!(repo.approve_proposal(&dirs, &p.id, "owner").await.is_err());
        assert_eq!(read(&dirs, &bot.id, "skills/a.md"), None);
        drop(held);
        assert_eq!(
            repo.approve_proposal(&dirs, &p.id, "owner")
                .await
                .unwrap()
                .state,
            ProposalState::Approved
        );

        for path in ["index.md", "../agent.md", "digests/day/x.md"] {
            let bad = repo
                .hold(
                    ProposalKind::HeldEdit,
                    Some(&bot.id),
                    json!({"files": [{"path": path, "after": "x"}]}),
                    BTreeMap::from([(path.to_string(), None)]),
                )
                .await
                .unwrap();
            assert!(
                repo.approve_proposal(&dirs, &bad.id, "owner")
                    .await
                    .is_err(),
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn approve_refuses_symlinked_parent_and_writes_nothing() {
        let (tmp, dirs, repo, bot) = setup().await;
        write(&dirs, &bot.id, "skills/keep.md", "# Keep\n");
        write(&dirs, &bot.id, "facts/b.md", "# B\n");
        let write_p = repo
            .hold(
                ProposalKind::HeldEdit,
                Some(&bot.id),
                json!({"files": [{"path": "skills/a.md", "after": "# A\n"}]}),
                BTreeMap::from([("skills/a.md".to_string(), None)]),
            )
            .await
            .unwrap();
        let remove_p = repo
            .hold(
                ProposalKind::LargeRemoval,
                Some(&bot.id),
                json!({"files": [{"path": "facts/b.md", "after": null}]}),
                BTreeMap::from([("facts/b.md".to_string(), Some(sha256_hex("# B\n")))]),
            )
            .await
            .unwrap();
        // The bot swaps both folders for links to folders outside its memory,
        // the removal target with the same text so the hash would still match.
        let out_skills = tmp.path().join("outside-skills");
        let out_facts = tmp.path().join("outside-facts");
        std::fs::create_dir_all(&out_skills).unwrap();
        std::fs::create_dir_all(&out_facts).unwrap();
        std::fs::write(out_facts.join("b.md"), "# B\n").unwrap();
        let mem = dirs.kronbot_memory_dir(&bot.id);
        std::fs::remove_dir_all(mem.join("skills")).unwrap();
        std::fs::remove_dir_all(mem.join("facts")).unwrap();
        std::os::unix::fs::symlink(&out_skills, mem.join("skills")).unwrap();
        std::os::unix::fs::symlink(&out_facts, mem.join("facts")).unwrap();

        for p in [&write_p, &remove_p] {
            let err = repo.approve_proposal(&dirs, &p.id, "owner").await;
            assert!(err.is_err(), "{:?}", p.kind);
        }
        assert_eq!(std::fs::read_dir(&out_skills).unwrap().count(), 0);
        assert_eq!(
            std::fs::read_to_string(out_facts.join("b.md")).unwrap(),
            "# B\n"
        );
        assert!(!mem
            .join("archive")
            .read_dir()
            .map(|mut d| d.next().is_some())
            .unwrap_or(false));
        let open = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Proposed))
            .await
            .unwrap();
        assert_eq!(open.len(), 2);
        assert!(repo
            .list_memory_revisions(&bot.id, 10)
            .await
            .unwrap()
            .is_empty());

        // A target that is itself a symlink is refused too.
        std::fs::remove_file(mem.join("skills")).unwrap();
        std::fs::create_dir(mem.join("skills")).unwrap();
        std::os::unix::fs::symlink(out_facts.join("b.md"), mem.join("skills/a.md")).unwrap();
        assert!(repo
            .approve_proposal(&dirs, &write_p.id, "owner")
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(out_facts.join("b.md")).unwrap(),
            "# B\n"
        );
    }

    #[tokio::test]
    async fn approve_refuses_dotdot_or_absolute_path() {
        let (tmp, dirs, repo, bot) = setup().await;
        let abs = tmp.path().join("abs.md").to_string_lossy().into_owned();
        for path in [
            "../x.md",
            "skills/../../x.md",
            abs.as_str(),
            "./skills/x.md",
        ] {
            let p = repo
                .hold(
                    ProposalKind::HeldEdit,
                    Some(&bot.id),
                    json!({"files": [{"path": path, "after": "x"}]}),
                    BTreeMap::from([(path.to_string(), None)]),
                )
                .await
                .unwrap();
            assert!(
                repo.approve_proposal(&dirs, &p.id, "owner").await.is_err(),
                "{path}"
            );
            let state = repo
                .list_proposals(Some(&bot.id), None)
                .await
                .unwrap()
                .into_iter()
                .find(|q| q.id == p.id)
                .unwrap()
                .state;
            assert_eq!(state, ProposalState::Proposed, "{path}");
        }
        assert!(!tmp.path().join("abs.md").exists());
        assert!(!dirs.kronbot_dir(&bot.id).join("x.md").exists());
    }

    #[tokio::test]
    async fn reject_writes_nothing() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let p = repo
            .hold(
                ProposalKind::LargeRemoval,
                Some(&bot.id),
                json!({"files": [{"path": "facts/a.md", "after": null}]}),
                BTreeMap::from([("facts/a.md".to_string(), Some(sha256_hex("# A\n")))]),
            )
            .await
            .unwrap();
        write(&dirs, &bot.id, "facts/a.md", "# A\n");
        let out = repo.reject_proposal(&p.id, "owner").await.unwrap();
        assert_eq!(out.state, ProposalState::Rejected);
        assert_eq!(read(&dirs, &bot.id, "facts/a.md").as_deref(), Some("# A\n"));
        assert!(repo
            .list_memory_revisions(&bot.id, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn trust_revision_clears_label_and_hosts() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let rev = repo
            .record_revision(
                &dirs,
                NewRevision {
                    bot: &bot,
                    file: "facts/a.md",
                    before: Some("# A\n"),
                    after: Some("# A\n- see https://new.example/x\n"),
                    source: RevisionSource::Run,
                    run_id: None,
                    author: "bot",
                    rank: "bot",
                    source_trust: "exposed",
                    suspect: &["new-host".to_string()],
                    over_limit: false,
                    r#override: false,
                    orphaned: false,
                    consolidation_id: None,
                    entity_id: None,
                },
            )
            .await
            .unwrap();
        repo.note_hosts(&bot.id, &["new.example".into()], Trust::Exposed, &rev.id)
            .await
            .unwrap();
        assert!(repo.known_hosts(&bot.id).await.unwrap().is_empty());
        repo.trust_revision(&rev.id).await.unwrap();
        assert!(repo
            .get_memory_revision(&rev.id)
            .await
            .unwrap()
            .trust_cleared_at
            .is_some());
        assert!(repo
            .known_hosts(&bot.id)
            .await
            .unwrap()
            .contains("new.example"));
        let cleared: i64 = sqlx::query_scalar(
            "SELECT cleared_harmless FROM memory_check_stats WHERE kronbot_id=? AND rule_id='new-host'",
        )
        .bind(&bot.id)
        .fetch_one(&repo.pool)
        .await
        .unwrap();
        assert_eq!(cleared, 1);
        assert!(repo.trust_revision("missing").await.is_err());
    }
}
