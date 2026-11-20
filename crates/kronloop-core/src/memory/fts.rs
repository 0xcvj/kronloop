//! Full-text search over knowledge files (spec §8.4). One `memory_fts` row
//! per heading section of a file, with the title and aliases on every row
//! and the summary on the first. `index.md`, digests, the archive and
//! legacy files are not indexed. Ranking is lexical, not truth.

use super::entity::split_sections;
use super::index::{scope_of, Parsed};
use super::{Kind, Status};
use crate::db::Repo;
use crate::errors::CoreResult;
use sqlx::SqliteConnection;
use std::collections::BTreeSet;

/// At most this many terms go into one query.
const MAX_TERMS: usize = 32;

/// One file that matched, with its best section.
#[derive(Debug, Clone, PartialEq)]
pub struct FtsHit {
    pub entity_id: String,
    pub kind: Kind,
    pub path: String,
    pub title: String,
    pub status: Status,
    /// The best-matching section heading (`""` for the text before the first heading).
    pub heading: String,
    /// A short excerpt of that section with the matches in `[…]`.
    pub snippet: String,
    /// bm25 rank: lower is better.
    pub rank: f64,
}

/// Turns any text into a safe FTS5 query: the words of `text`, each one a
/// quoted string, joined with `OR`. Operators, `*`, `NEAR(`, column filters
/// and quotes in the input are never passed through. Empty input or input
/// without words gives `""`.
pub fn fts_query_from_text(text: &str) -> String {
    let mut seen = BTreeSet::new();
    let mut terms = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() || !seen.insert(word.to_lowercase()) {
            continue;
        }
        terms.push(format!("\"{word}\""));
        if terms.len() == MAX_TERMS {
            break;
        }
    }
    terms.join(" OR ")
}

pub(crate) async fn delete_fts(
    conn: &mut SqliteConnection,
    scope: &str,
    id: &str,
) -> CoreResult<()> {
    sqlx::query("DELETE FROM memory_fts WHERE scope = ?1 AND entity_id = ?2")
        .bind(scope)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Replaces the rows of one file.
pub(crate) async fn write_fts(
    conn: &mut SqliteConnection,
    scope: &str,
    p: &Parsed,
    title: &str,
) -> CoreResult<()> {
    delete_fts(conn, scope, &p.id).await?;
    let aliases = p.fm.aliases.join(" ");
    let summary = p.fm.summary.clone().unwrap_or_default();
    let mut sections = split_sections(&p.body);
    if sections.first().map(|(h, _)| !h.is_empty()).unwrap_or(true) {
        sections.insert(0, (String::new(), String::new()));
    }
    for (i, (heading, text)) in sections.into_iter().enumerate() {
        let text = if i == 0 && !summary.is_empty() {
            format!("{summary}\n{text}")
        } else {
            text
        };
        sqlx::query(
            "INSERT INTO memory_fts(scope, entity_id, path, heading, title, aliases, text) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(scope)
        .bind(&p.id)
        .bind(&p.rel)
        .bind(&heading)
        .bind(title)
        .bind(&aliases)
        .bind(&text)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

impl Repo {
    /// Searches the bot's knowledge files. `query` is plain text and goes
    /// through [`fts_query_from_text`]. One hit per file, best first;
    /// `kinds` empty means every kind.
    pub async fn fts_search(
        &self,
        bot_id: &str,
        query: &str,
        kinds: &[Kind],
        limit: usize,
    ) -> CoreResult<Vec<FtsHit>> {
        let q = fts_query_from_text(query);
        if q.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        type Row = (String, String, String, String, String, String, String, f64);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT f.entity_id, e.kind, e.path, COALESCE(e.title, ''), e.status, f.heading, \
               snippet(memory_fts, 6, '[', ']', '\u{2026}', 12) AS snip, bm25(memory_fts) AS r \
             FROM memory_fts f JOIN memory_entities e ON e.scope = f.scope AND e.id = f.entity_id \
             WHERE memory_fts MATCH ?1 AND f.scope = ?2 ORDER BY r, f.entity_id LIMIT 1000",
        )
        .bind(&q)
        .bind(scope_of(bot_id))
        .fetch_all(&self.pool)
        .await?;
        let mut seen = BTreeSet::new();
        let mut hits = Vec::new();
        for (id, kind, path, title, status, heading, snippet, rank) in rows {
            let Some(kind) = Kind::parse(&kind) else {
                continue;
            };
            if !kinds.is_empty() && !kinds.contains(&kind) {
                continue;
            }
            if !seen.insert(id.clone()) {
                continue;
            }
            hits.push(FtsHit {
                entity_id: id,
                kind,
                path,
                title,
                status: Status::parse(&status).unwrap_or(Status::Active),
                heading,
                snippet,
                rank,
            });
            if hits.len() == limit {
                break;
            }
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::*;

    const OLD: &str = "2026-01-01T00:00:00Z";

    #[tokio::test]
    async fn fts_finds_alias() {
        let fx = Fixture::new().await;
        let now = ms("2026-11-20T00:00:00Z");
        fx.write(
            "decisions/telegram.md",
            &fm(
                "dec-telegram-first-3c1a",
                "decision",
                "Telegram is the first chat channel",
                OLD,
                "aliases: [kletskanaal, telegram-gateway]\nsummary: Desktop chat deferred.\n",
            ),
            "## Decision\nTelegram first.\n## Why\nPhones are always near.\n",
        );
        fx.write(
            "projects/other.md",
            &fm("prj-other-0000", "project", "Other", OLD, ""),
            "## State\nnothing\n",
        );
        // index.md is never indexed, even when it mentions the word.
        std::fs::write(fx.memory_dir().join("index.md"), "kletskanaal\n").unwrap();
        fx.refresh(
            &[
                "decisions/telegram.md".into(),
                "projects/other.md".into(),
                "index.md".into(),
            ],
            now,
        )
        .await;

        let hits = fx
            .repo
            .fts_search(&fx.bot.id, "kletskanaal", &[], 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].entity_id, "dec-telegram-first-3c1a");
        assert_eq!(hits[0].kind, Kind::Decision);
        // One hit per file even though every row carries the alias.
        let hits = fx
            .repo
            .fts_search(&fx.bot.id, "phones", &[], 10)
            .await
            .unwrap();
        assert_eq!(hits[0].heading, "Why");
        assert!(hits[0].snippet.contains("[Phones]"));
        let hits = fx
            .repo
            .fts_search(&fx.bot.id, "deferred", &[], 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1, "summary is indexed");
        // Kind filter.
        let hits = fx
            .repo
            .fts_search(&fx.bot.id, "kletskanaal", &[Kind::Project], 10)
            .await
            .unwrap();
        assert!(hits.is_empty());
    }

    #[tokio::test]
    async fn fts_raw_syntax_is_escaped() {
        let raw = "\"NEAR(\" OR *";
        let q = fts_query_from_text(raw);
        assert_eq!(q, "\"NEAR\" OR \"OR\"");
        assert_eq!(
            fts_query_from_text("title:x AND y* -z ^w"),
            "\"title\" OR \"x\" OR \"AND\" OR \"y\" OR \"z\" OR \"w\""
        );
        assert_eq!(fts_query_from_text("\"(*)\""), "");

        let fx = Fixture::new().await;
        let now = ms("2026-11-20T00:00:00Z");
        fx.write(
            "facts/near.md",
            &fm("fct-near-0000", "fact", "Near things", OLD, ""),
            "- near the window\n",
        );
        fx.refresh(&["facts/near.md".into()], now).await;
        let hits = fx.repo.fts_search(&fx.bot.id, raw, &[], 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert!(fx
            .repo
            .fts_search(&fx.bot.id, "\"(*)\"", &[], 10)
            .await
            .unwrap()
            .is_empty());
    }
}
