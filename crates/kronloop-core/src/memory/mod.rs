//! Layout 2 memory (spec §4): the file model shared by the loader, the
//! post-run commit, the index and sleep. Layout 1 (`MEMORY.md`) stays in
//! `crate::kronbot::memory` and is not touched by this module.

pub mod commit;
pub mod digest;
pub mod entity;
pub mod frontmatter;
pub mod fts;
pub mod health;
pub mod index;
pub mod limits;
pub mod links;
pub mod loader;
pub mod localtime;
pub mod manifest;
pub mod notes;
pub mod notifier;
pub mod owner;
pub mod prime;
pub mod proposals;
pub mod quarantine;
pub mod restore;
pub mod rules;
pub mod settings;
pub mod shape;
pub mod sleep;
pub mod test;
pub mod trust;
pub mod upgrade;
pub mod usage;

use crate::errors::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

/// Paths under `memory/` that Kronloop writes and the bot must not edit.
/// A trailing `/` means "this directory and everything in it".
pub const KRONLOOP_OWNED: [&str; 4] = ["index.md", "digests/", "archive/", "legacy/"];

/// The six knowledge kinds a bot may edit (spec §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Kind {
    Project,
    Decision,
    Fact,
    Person,
    Skill,
    Playbook,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Project,
        Kind::Decision,
        Kind::Fact,
        Kind::Person,
        Kind::Skill,
        Kind::Playbook,
    ];

    /// The folder under `memory/` that holds this kind. The playbook is the
    /// single file `memory/playbook.md`, so its folder is `""`.
    pub fn dir(self) -> &'static str {
        match self {
            Kind::Project => "projects",
            Kind::Decision => "decisions",
            Kind::Fact => "facts",
            Kind::Person => "people",
            Kind::Skill => "skills",
            Kind::Playbook => "",
        }
    }

    /// The id prefix (spec §4.3). The spec names five; the playbook's `pbk`
    /// is this module's choice (the playbook is one file per bot).
    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Project => "prj",
            Kind::Decision => "dec",
            Kind::Fact => "fct",
            Kind::Person => "per",
            Kind::Skill => "skl",
            Kind::Playbook => "pbk",
        }
    }

    /// The `kind:` value in frontmatter.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Project => "project",
            Kind::Decision => "decision",
            Kind::Fact => "fact",
            Kind::Person => "person",
            Kind::Skill => "skill",
            Kind::Playbook => "playbook",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Status {
    Active,
    Dormant,
    Superseded,
    Retired,
    Archived,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Active => "active",
            Status::Dormant => "dormant",
            Status::Superseded => "superseded",
            Status::Retired => "retired",
            Status::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<Status> {
        [
            Status::Active,
            Status::Dormant,
            Status::Superseded,
            Status::Retired,
            Status::Archived,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }
}

/// Who last wrote a file (spec §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Author {
    Owner,
    Bot,
    Helper,
    OtherBot,
    Sleep,
}

impl Author {
    pub fn as_str(self) -> &'static str {
        match self {
            Author::Owner => "owner",
            Author::Bot => "bot",
            Author::Helper => "helper",
            Author::OtherBot => "other_bot",
            Author::Sleep => "sleep",
        }
    }

    pub fn parse(s: &str) -> Option<Author> {
        [
            Author::Owner,
            Author::Bot,
            Author::Helper,
            Author::OtherBot,
            Author::Sleep,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
    }
}

/// Who last stated something (spec §6.3): `owner > bot > helper > other_bot`.
/// The derived `Ord` follows declaration order, so the variants are listed
/// lowest first and `Rank::Owner` compares highest.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Rank {
    OtherBot,
    Helper,
    Bot,
    Owner,
}

impl Rank {
    pub fn as_str(self) -> &'static str {
        match self {
            Rank::Owner => "owner",
            Rank::Bot => "bot",
            Rank::Helper => "helper",
            Rank::OtherBot => "other_bot",
        }
    }

    pub fn parse(s: &str) -> Option<Rank> {
        [Rank::Owner, Rank::Bot, Rank::Helper, Rank::OtherBot]
            .into_iter()
            .find(|v| v.as_str() == s)
    }
}

/// What the run that wrote something could and did read (spec §12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Trust {
    Owner,
    Clean,
    Exposed,
    External,
}

impl Trust {
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::Owner => "owner",
            Trust::Clean => "clean",
            Trust::Exposed => "exposed",
            Trust::External => "external",
        }
    }

    pub fn parse(s: &str) -> Option<Trust> {
        [Trust::Owner, Trust::Clean, Trust::Exposed, Trust::External]
            .into_iter()
            .find(|v| v.as_str() == s)
    }
}

/// `importance:` in frontmatter (spec §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Importance {
    Normal,
    High,
}

impl Importance {
    pub fn as_str(self) -> &'static str {
        match self {
            Importance::Normal => "normal",
            Importance::High => "high",
        }
    }

    pub fn parse(s: &str) -> Option<Importance> {
        match s {
            "normal" => Some(Importance::Normal),
            "high" => Some(Importance::High),
            _ => None,
        }
    }
}

/// True when `rel` (a path relative to `memory/`, `/`-separated) is a
/// Kronloop-owned file or lies inside a Kronloop-owned folder.
pub fn is_kronloop_owned(rel: &str) -> bool {
    KRONLOOP_OWNED
        .iter()
        .any(|owned| match owned.strip_suffix('/') {
            Some(dir) => rel == dir || rel.starts_with(owned),
            None => rel == *owned,
        })
}

/// Start-up self-test: create, fill and query a temporary FTS5 table.
/// Fails loudly when the linked SQLite was built without FTS5.
pub async fn fts5_self_test(pool: &SqlitePool) -> CoreResult<()> {
    let fail = |e: sqlx::Error| {
        CoreError::Config(format!(
            "SQLite FTS5 self-test failed (is FTS5 compiled in?): {e}"
        ))
    };
    // Temp tables live on one connection, so hold one for the whole test.
    let mut conn = pool.acquire().await?;
    sqlx::query("DROP TABLE IF EXISTS temp.kronloop_fts5_selftest")
        .execute(&mut *conn)
        .await
        .map_err(fail)?;
    sqlx::query("CREATE VIRTUAL TABLE temp.kronloop_fts5_selftest USING fts5(body)")
        .execute(&mut *conn)
        .await
        .map_err(fail)?;
    sqlx::query(
        "INSERT INTO temp.kronloop_fts5_selftest(body) VALUES ('kronloop memory self test')",
    )
    .execute(&mut *conn)
    .await
    .map_err(fail)?;
    let hits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM temp.kronloop_fts5_selftest WHERE kronloop_fts5_selftest MATCH 'memory'",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(fail)?;
    sqlx::query("DROP TABLE temp.kronloop_fts5_selftest")
        .execute(&mut *conn)
        .await
        .map_err(fail)?;
    if hits != 1 {
        return Err(CoreError::Config(format!(
            "SQLite FTS5 self-test failed: expected 1 match, got {hits}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fts5_self_test_passes() {
        let repo = crate::db::Repo::open_in_memory().await.unwrap();
        fts5_self_test(&repo.pool).await.unwrap();
        // Twice in a row on the same connection: the temp table is cleaned up.
        fts5_self_test(&repo.pool).await.unwrap();
    }

    #[test]
    fn rank_order_owner_highest() {
        assert!(Rank::Owner > Rank::Bot);
        assert!(Rank::Bot > Rank::Helper);
        assert!(Rank::Helper > Rank::OtherBot);
    }

    #[test]
    fn kind_names_and_prefixes() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.as_str()), Some(k));
        }
        assert_eq!(Kind::Project.dir(), "projects");
        assert_eq!(Kind::Person.dir(), "people");
        assert_eq!(Kind::Decision.prefix(), "dec");
        assert_eq!(Kind::Skill.prefix(), "skl");
    }

    #[test]
    fn kronloop_owned_paths() {
        assert!(is_kronloop_owned("index.md"));
        assert!(is_kronloop_owned("digests/day/2026-11-19.md"));
        assert!(is_kronloop_owned("archive/2026-11/x.md"));
        assert!(is_kronloop_owned("legacy/MEMORY.md"));
        assert!(!is_kronloop_owned("projects/index.md"));
        assert!(!is_kronloop_owned("digestsx.md"));
    }
}
