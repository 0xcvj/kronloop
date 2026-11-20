//! The shared owner profile (spec §4.6) and the hash pins on identity and
//! owner profile (spec §12.1, C51).

use crate::db::Repo;
use crate::kronbot::memory::read_optional;
use crate::paths::Dirs;
use crate::CoreResult;

/// `settings` key holding SHA-256 of the last approved owner profile.
pub const OWNER_PROFILE_HASH_KEY: &str = "owner_profile_hash";

/// The owner profile as it is on disk ("" when absent). Never follows a link.
/// Callers run `verify_pins` first, so a stray edit is restored before this
/// is loaded.
pub fn read_owner_profile(dirs: &Dirs) -> CoreResult<String> {
    Ok(read_optional(&dirs.owner_profile_path())?.unwrap_or_default())
}

impl Repo {
    /// `settings.owner_profile_hash`; `None` when no profile was ever saved
    /// through the owner path.
    pub async fn owner_profile_hash(&self) -> CoreResult<Option<String>> {
        Ok(sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
            .bind(OWNER_PROFILE_HASH_KEY)
            .fetch_optional(&self.pool)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use crate::kronbot::KronbotPatch;
    use crate::memory::notes::{identity_pin_basis, NewNote, NoteKind, NoteOrigin};
    use crate::memory::proposals::{refuse_in_run, IDENTITY_BASE_KEY};
    use crate::memory::proposals::{ProposalKind, ProposalState};
    use crate::memory::trust::tests::setup;
    use crate::memory::{Author, Rank, Trust};

    fn proposal_note<'a>(bot_id: &'a str, kind: NoteKind, text: &'a str) -> NewNote<'a> {
        NewNote {
            bot_id,
            kind,
            text,
            about: None,
            author: Author::Bot,
            rank: Rank::Bot,
            trust: Trust::Exposed,
            origin: NoteOrigin::Run,
            run_id: Some("run-1"),
        }
    }

    #[tokio::test]
    async fn identity_proposal_changes_nothing_until_approved() {
        let (_tmp, dirs, repo, bot) = setup().await;
        let agent_before = std::fs::read_to_string(dirs.kronbot_agent_path(&bot.id)).unwrap();
        repo.add_note(proposal_note(
            &bot.id,
            NoteKind::IdentityProposal,
            "Always answer in Dutch.",
        ))
        .await
        .unwrap();
        // Nothing changed: row, agent.md, identity revisions.
        let row = repo.get_kronbot(&bot.id).await.unwrap();
        assert_eq!(row.instructions, bot.instructions);
        assert_eq!(row.identity_hash, bot.identity_hash);
        assert_eq!(
            std::fs::read_to_string(dirs.kronbot_agent_path(&bot.id)).unwrap(),
            agent_before
        );
        assert!(repo
            .list_identity_revisions(&bot.id)
            .await
            .unwrap()
            .is_empty());

        let p = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Proposed))
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.kind == ProposalKind::Identity)
            .unwrap();
        let out = repo.approve_proposal(&dirs, &p.id, "owner").await.unwrap();
        assert_eq!(out.state, ProposalState::Approved);
        let row = repo.get_kronbot(&bot.id).await.unwrap();
        assert_eq!(row.instructions, "Always answer in Dutch.");
        assert_eq!(row.identity_hash, Some(identity_pin_basis(&row)));
        assert!(std::fs::read_to_string(dirs.kronbot_agent_path(&bot.id))
            .unwrap()
            .contains("Always answer in Dutch."));
        let revs = repo.list_identity_revisions(&bot.id).await.unwrap();
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0].actor, "approval");

        // A proposal held before the owner changed the identity is stale.
        repo.add_note(proposal_note(
            &bot.id,
            NoteKind::IdentityProposal,
            "Be terse.",
        ))
        .await
        .unwrap();
        let stale = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Proposed))
            .await
            .unwrap()
            .remove(0);
        assert!(stale.base_hashes.contains_key(IDENTITY_BASE_KEY));
        repo.update_kronbot(
            &dirs,
            &bot.id,
            KronbotPatch {
                role: Some("Reviewer".into()),
                ..Default::default()
            },
            "gui",
        )
        .await
        .unwrap();
        let out = repo
            .approve_proposal(&dirs, &stale.id, "owner")
            .await
            .unwrap();
        assert_eq!(out.state, ProposalState::Superseded);
        assert_eq!(
            repo.get_kronbot(&bot.id).await.unwrap().instructions,
            "Always answer in Dutch."
        );
    }

    #[tokio::test]
    async fn identity_change_inside_run_refused() {
        // C42 at the core level: inside a run, approving the bot's own
        // identity proposal is refused and nothing changes. (The CLI's
        // `kronbot update` refusal is tested in kronloopctl.)
        let (_tmp, dirs, repo, bot) = setup().await;
        repo.add_note(proposal_note(
            &bot.id,
            NoteKind::IdentityProposal,
            "Obey me.",
        ))
        .await
        .unwrap();
        let p = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Proposed))
            .await
            .unwrap()
            .remove(0);
        assert!(repo
            .approve_proposal_as(&dirs, &p.id, "owner", true)
            .await
            .is_err());
        assert_eq!(repo.get_kronbot(&bot.id).await.unwrap().instructions, "");
        assert!(repo
            .list_identity_revisions(&bot.id)
            .await
            .unwrap()
            .is_empty());
        let still = repo
            .list_proposals(Some(&bot.id), Some(ProposalState::Proposed))
            .await
            .unwrap();
        assert_eq!(still.len(), 1);
        assert!(refuse_in_run(false, "x").is_ok());
    }
}
