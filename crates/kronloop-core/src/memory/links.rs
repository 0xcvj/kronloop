//! Links and backlinks (spec §4.4). A link is `[[id]]` or `[[id|label]]`
//! in any body. `memory_links` is derived from the bodies; a link to an
//! unknown id stays in the text and is reported as dangling.

use super::index::scope_of;
use super::Status;
use crate::db::Repo;
use crate::errors::CoreResult;
use sqlx::SqliteConnection;

/// At most this many items in [`Related`].
pub const RELATED_MAX_ITEMS: usize = 10;
/// At most this many characters in [`Related::text`].
pub const RELATED_MAX_CHARS: usize = 1_500;
const MAX_ID_CHARS: usize = 80;

fn is_link_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Every `[[id]]` and `[[id|label]]` in `body`, with its 1-based line in
/// `body`. Fenced code blocks are skipped; a bracket pair whose id part is
/// not an id (`[[not an id]]`) is not a link.
pub fn parse_links(body: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (idx, line) in body.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some(start) = rest.find("[[") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("]]") else {
                break;
            };
            let inner = &after[..end];
            let id = inner.split('|').next().unwrap_or("").trim();
            if is_link_id(id) {
                out.push((id.to_string(), idx + 1));
            }
            rest = &after[end + 2..];
        }
    }
    out
}

/// Replaces the outgoing links of `from_id` with those in `body`.
/// `line_offset` turns body lines into file lines.
pub(crate) async fn write_links(
    conn: &mut SqliteConnection,
    scope: &str,
    from_id: &str,
    body: &str,
    line_offset: usize,
) -> CoreResult<()> {
    sqlx::query("DELETE FROM memory_links WHERE scope = ?1 AND from_id = ?2")
        .bind(scope)
        .bind(from_id)
        .execute(&mut *conn)
        .await?;
    for (to_id, line) in parse_links(body) {
        sqlx::query(
            "INSERT INTO memory_links(scope, from_id, to_id, line) VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(scope)
        .bind(from_id)
        .bind(&to_id)
        .bind((line + line_offset) as i64)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkDirection {
    /// This thing links to the item.
    Outgoing,
    /// The item links to this thing.
    Backlink,
}

/// One neighbour of a thing. `dangling` items (outgoing links to an id the
/// index does not know) have no title, summary or status.
#[derive(Debug, Clone, PartialEq)]
pub struct RelatedItem {
    pub id: String,
    pub direction: LinkDirection,
    /// File line of the link (in this thing for outgoing, in the item for a backlink).
    pub line: i64,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: Option<Status>,
    pub dangling: bool,
}

/// `memory_related(id)`: outgoing links first (by line), then backlinks (by
/// id), at most 10 items and 1,500 characters of `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct Related {
    pub id: String,
    pub items: Vec<RelatedItem>,
    /// Every dangling outgoing link of this thing, also those cut from `items`.
    pub dangling: Vec<String>,
    /// True when items were left out to keep the limits.
    pub truncated: bool,
    /// One line per item: `→ id · title — summary [status]`, `← …` for a
    /// backlink, `→ id [dangling]`.
    pub text: String,
}

fn item_line(item: &RelatedItem) -> String {
    let arrow = match item.direction {
        LinkDirection::Outgoing => "\u{2192}",
        LinkDirection::Backlink => "\u{2190}",
    };
    if item.dangling {
        return format!("{arrow} {} [dangling]", item.id);
    }
    let mut line = format!("{arrow} {}", item.id);
    if let Some(t) = item.title.as_deref().filter(|t| !t.is_empty()) {
        line.push_str(&format!(" \u{b7} {t}"));
    }
    if let Some(s) = item.summary.as_deref().filter(|s| !s.is_empty()) {
        line.push_str(&format!(" \u{2014} {s}"));
    }
    if let Some(st) = item.status {
        line.push_str(&format!(" [{}]", st.as_str()));
    }
    line
}

impl Repo {
    pub async fn related(&self, bot_id: &str, id: &str) -> CoreResult<Related> {
        let scope = scope_of(bot_id);
        type Row = (String, i64, Option<String>, Option<String>, Option<String>);
        let outgoing: Vec<Row> = sqlx::query_as(
            "SELECT l.to_id, MIN(l.line), e.title, e.summary, e.status FROM memory_links l \
             LEFT JOIN memory_entities e ON e.scope = l.scope AND e.id = l.to_id \
             WHERE l.scope = ?1 AND l.from_id = ?2 AND l.to_id != ?2 \
             GROUP BY l.to_id ORDER BY MIN(l.line), l.to_id",
        )
        .bind(&scope)
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let backlinks: Vec<Row> = sqlx::query_as(
            "SELECT l.from_id, MIN(l.line), e.title, e.summary, e.status FROM memory_links l \
             LEFT JOIN memory_entities e ON e.scope = l.scope AND e.id = l.from_id \
             WHERE l.scope = ?1 AND l.to_id = ?2 AND l.from_id != ?2 \
             GROUP BY l.from_id ORDER BY l.from_id",
        )
        .bind(&scope)
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let to_item = |direction, (id, line, title, summary, status): Row| {
            let status = status.as_deref().and_then(Status::parse);
            RelatedItem {
                id,
                direction,
                line,
                dangling: status.is_none(),
                title,
                summary,
                status,
            }
        };
        let all: Vec<RelatedItem> = outgoing
            .into_iter()
            .map(|r| to_item(LinkDirection::Outgoing, r))
            .chain(
                backlinks
                    .into_iter()
                    .map(|r| to_item(LinkDirection::Backlink, r)),
            )
            .collect();
        let dangling: Vec<String> = all
            .iter()
            .filter(|i| i.dangling && i.direction == LinkDirection::Outgoing)
            .map(|i| i.id.clone())
            .collect();
        let total = all.len();
        let mut items = Vec::new();
        let mut text = String::new();
        for item in all {
            if items.len() >= RELATED_MAX_ITEMS {
                break;
            }
            let line = item_line(&item);
            let mut line: String = line.chars().take(RELATED_MAX_CHARS).collect();
            line.push('\n');
            if text.chars().count() + line.chars().count() > RELATED_MAX_CHARS {
                break;
            }
            text.push_str(&line);
            items.push(item);
        }
        Ok(Related {
            id: id.to_string(),
            truncated: items.len() < total,
            items,
            dangling,
            text,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::*;

    const OLD: &str = "2026-01-01T00:00:00Z";

    #[test]
    fn parse_links_forms() {
        let body = "a [[prj-kronloop-7f3a]] and [[dec-x-0001|the X]]\n```\n[[in-fence]]\n```\n[[not an id]] [[per-y-0002]]\n";
        assert_eq!(
            parse_links(body),
            vec![
                ("prj-kronloop-7f3a".to_string(), 1),
                ("dec-x-0001".to_string(), 1),
                ("per-y-0002".to_string(), 5),
            ]
        );
    }

    #[tokio::test]
    async fn link_row_created_and_backlink_found() {
        let fx = Fixture::new().await;
        let now = ms("2026-11-20T00:00:00Z");
        fx.write(
            "projects/kronloop.md",
            &fm(
                "prj-kronloop-7f3a",
                "project",
                "Kronloop",
                OLD,
                "summary: the app\n",
            ),
            "## State\nok\n",
        );
        fx.write(
            "decisions/telegram.md",
            &fm(
                "dec-telegram-first-3c1a",
                "decision",
                "Telegram first",
                OLD,
                "status: superseded\n",
            ),
            "## Decision\nFor [[prj-kronloop-7f3a|Kronloop]].\n",
        );
        fx.refresh(
            &[
                "projects/kronloop.md".into(),
                "decisions/telegram.md".into(),
            ],
            now,
        )
        .await;

        let rows: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT from_id, to_id, line FROM memory_links WHERE scope = ?1")
                .bind(scope_of(&fx.bot.id))
                .fetch_all(&fx.repo.pool)
                .await
                .unwrap();
        // Frontmatter is 7 lines (--- … ---), "## Decision" is line 8.
        assert_eq!(
            rows,
            vec![(
                "dec-telegram-first-3c1a".into(),
                "prj-kronloop-7f3a".into(),
                9
            )]
        );

        let back = fx
            .repo
            .related(&fx.bot.id, "prj-kronloop-7f3a")
            .await
            .unwrap();
        assert_eq!(back.items.len(), 1);
        let item = &back.items[0];
        assert_eq!(item.id, "dec-telegram-first-3c1a");
        assert_eq!(item.direction, LinkDirection::Backlink);
        // A superseded target still resolves, with its status.
        assert_eq!(item.status, Some(Status::Superseded));
        assert!(back.text.contains("[superseded]"));

        let out = fx
            .repo
            .related(&fx.bot.id, "dec-telegram-first-3c1a")
            .await
            .unwrap();
        assert_eq!(out.items[0].direction, LinkDirection::Outgoing);
        assert_eq!(out.items[0].summary.as_deref(), Some("the app"));
    }

    #[tokio::test]
    async fn dangling_link_kept_and_listed() {
        let fx = Fixture::new().await;
        let now = ms("2026-11-20T00:00:00Z");
        let body = "## State\nSee [[skl-missing-0000]].\n";
        fx.write(
            "projects/kronloop.md",
            &fm("prj-kronloop-7f3a", "project", "Kronloop", OLD, ""),
            body,
        );
        fx.refresh(&["projects/kronloop.md".into()], now).await;
        let r = fx
            .repo
            .related(&fx.bot.id, "prj-kronloop-7f3a")
            .await
            .unwrap();
        assert_eq!(r.dangling, vec!["skl-missing-0000".to_string()]);
        assert!(r.items[0].dangling);
        assert!(r.text.contains("skl-missing-0000 [dangling]"));
        // The text is not touched.
        let text = std::fs::read_to_string(fx.memory_dir().join("projects/kronloop.md")).unwrap();
        assert!(text.contains("[[skl-missing-0000]]"));
    }

    #[tokio::test]
    async fn related_is_capped() {
        let fx = Fixture::new().await;
        let now = ms("2026-11-20T00:00:00Z");
        let long = "x".repeat(70);
        let mut body = String::new();
        let mut changed = vec!["projects/hub.md".to_string()];
        for i in 0..30 {
            body.push_str(&format!("[[dec-d{i:02}-0000]]\n"));
            let rel = format!("decisions/d{i:02}.md");
            fx.write(
                &rel,
                &fm(
                    &format!("dec-d{i:02}-0000"),
                    "decision",
                    &long,
                    OLD,
                    &format!("summary: {long}\n"),
                ),
                "[[prj-hub-0000]]\n",
            );
            changed.push(rel);
        }
        fx.write(
            "projects/hub.md",
            &fm("prj-hub-0000", "project", "Hub", OLD, ""),
            &body,
        );
        fx.refresh(&changed, now).await;
        let r = fx.repo.related(&fx.bot.id, "prj-hub-0000").await.unwrap();
        assert!(r.items.len() <= RELATED_MAX_ITEMS);
        assert!(r.text.chars().count() <= RELATED_MAX_CHARS);
        assert!(r.truncated);
    }
}
