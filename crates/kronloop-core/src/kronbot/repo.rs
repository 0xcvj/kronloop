use super::{agent, avatar_color_for, slugify, validate, Kronbot, KronbotPatch, NewKronbot};
use crate::{db::Repo, paths::Dirs, CoreResult};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct IdentityRevision {
    pub id: String,
    pub kronbot_id: String,
    #[sqlx(rename = "before_json", json)]
    pub before: serde_json::Value,
    #[sqlx(rename = "after_json", json)]
    pub after: serde_json::Value,
    pub actor: String,
    pub created_at: i64,
}

fn identity(b: &Kronbot) -> serde_json::Value {
    serde_json::json!({"name": b.name, "role": b.role,
        "instructions": b.instructions, "working_style": b.working_style})
}

/// Save-time runtime rules for a Kronbot: its default runtime must be one
/// this build runs, and a local default needs a `default_model`.
fn check_bot_runtime(
    runtime: Option<&crate::runtime::RuntimeSpec>,
    model: Option<&str>,
) -> CoreResult<()> {
    if let Some(runtime) = runtime {
        crate::runtime::validate_runtime(runtime)?;
        crate::runtime::validate_local_model(runtime, model).map_err(|e| match e {
            crate::CoreError::Validation { message, .. } => crate::CoreError::Validation {
                field: "default_model".into(),
                message,
            },
            other => other,
        })?;
    }
    Ok(())
}

impl Repo {
    pub async fn create_kronbot(&self, dirs: &Dirs, new: NewKronbot) -> CoreResult<Kronbot> {
        check_bot_runtime(new.default_runtime.as_ref(), new.default_model.as_deref())?;
        if let Some(model) = &new.default_model {
            crate::runtime::validate_model("default_model", model)?;
        }
        let limit = new.memory_char_limit.unwrap_or(4000);
        validate(&new.name, limit)?;
        let id = uuid::Uuid::now_v7().to_string();
        let now = chrono::Utc::now().timestamp_millis();
        let base = slugify(&new.name);
        let mut suffix = 1;
        loop {
            let slug = if suffix == 1 {
                base.clone()
            } else {
                format!("{base}-{suffix}")
            };
            let result = sqlx::query(
                "INSERT INTO kronbots (id,name,slug,role,instructions,working_style,avatar_color,
                 default_model,default_tools,default_secret_keys,default_cwd,memory_enabled,
                 memory_char_limit,created_at,updated_at,default_runtime,memory_trust_policy)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )
            .bind(&id)
            .bind(&new.name)
            .bind(&slug)
            .bind(&new.role)
            .bind(&new.instructions)
            .bind(&new.working_style)
            .bind(avatar_color_for(&slug))
            .bind(&new.default_model)
            .bind(
                new.default_tools
                    .as_ref()
                    .map(|v| serde_json::to_string(v).unwrap()),
            )
            .bind(serde_json::to_string(&new.default_secret_keys).unwrap())
            .bind(&new.default_cwd)
            .bind(new.memory_enabled.unwrap_or(true))
            .bind(limit)
            .bind(now)
            .bind(now)
            .bind(
                new.default_runtime
                    .as_ref()
                    .map(|v| serde_json::to_string(v).unwrap()),
            )
            // Written here, not left to the column default (A11: standard).
            .bind(crate::memory::trust::TrustPolicy::Standard.as_str())
            .execute(&self.pool)
            .await;
            match result {
                Ok(_) => break,
                Err(sqlx::Error::Database(e))
                    if e.is_unique_violation() && e.message().contains("kronbots.slug") =>
                {
                    suffix += 1;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let b = self.get_kronbot(&id).await?;
        dirs.ensure_kronbot(&b.id)?;
        agent::write_agent_file(dirs, &b)?;
        Ok(b)
    }

    pub async fn get_kronbot(&self, id_or_slug: &str) -> CoreResult<Kronbot> {
        Ok(
            sqlx::query_as("SELECT * FROM kronbots WHERE (id=? OR slug=?) AND deleted_at IS NULL")
                .bind(id_or_slug)
                .bind(id_or_slug)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn list_kronbots(&self) -> CoreResult<Vec<Kronbot>> {
        Ok(sqlx::query_as(
            "SELECT * FROM kronbots WHERE deleted_at IS NULL ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn update_kronbot(
        &self,
        dirs: &Dirs,
        id: &str,
        patch: KronbotPatch,
        actor: &str,
    ) -> CoreResult<Kronbot> {
        if !["gui", "cli", "approval", "template"].contains(&actor) {
            return Err(crate::CoreError::Validation {
                field: "actor".into(),
                message: "must be gui, cli, approval or template".into(),
            });
        }
        let mut tx = self.pool.begin().await?;
        let mut b: Kronbot =
            sqlx::query_as("SELECT * FROM kronbots WHERE (id=? OR slug=?) AND deleted_at IS NULL")
                .bind(id)
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        let before_identity = identity(&b);
        // Runtime rules are checked when the save touches them, so a bot on a
        // retired runtime can still have its identity or memory edited.
        let runtime_touched = patch.default_runtime.is_some() || patch.default_model.is_some();
        if let Some(v) = patch.name {
            b.name = v;
        }
        if let Some(v) = patch.role {
            b.role = v;
        }
        if let Some(v) = patch.instructions {
            b.instructions = v;
        }
        if let Some(v) = patch.working_style {
            b.working_style = v;
        }
        if let Some(v) = patch.avatar_color {
            b.avatar_color = v;
        }
        if let Some(v) = patch.default_runtime {
            b.default_runtime = v;
        }
        if let Some(v) = patch.default_model {
            b.default_model = v;
        }
        if let Some(v) = patch.default_tools {
            b.default_tools = v;
        }
        if let Some(v) = patch.default_secret_keys {
            b.default_secret_keys = v;
        }
        if let Some(v) = patch.default_cwd {
            b.default_cwd = v;
        }
        if let Some(v) = patch.memory_enabled {
            b.memory_enabled = v;
        }
        if let Some(v) = patch.memory_char_limit {
            b.memory_char_limit = v;
        }
        validate(&b.name, b.memory_char_limit)?;
        if runtime_touched {
            check_bot_runtime(b.default_runtime.as_ref(), b.default_model.as_deref())?;
        }
        if let Some(model) = &b.default_model {
            crate::runtime::validate_model("default_model", model)?;
        }
        b.updated_at = chrono::Utc::now().timestamp_millis();
        let after_identity = identity(&b);
        let identity_changed = before_identity != after_identity;
        // The generated file also includes model/tools settings. Keep an existing
        // pin current when those owner settings change, without an identity revision.
        if identity_changed || b.identity_hash.is_some() {
            b.identity_hash = Some(format!(
                "{:x}",
                Sha256::digest(agent::render_agent_md(&b).as_bytes())
            ));
        }
        sqlx::query(
            "UPDATE kronbots SET name=?,role=?,instructions=?,working_style=?,avatar_color=?,
            default_model=?,default_tools=?,default_secret_keys=?,default_cwd=?,memory_enabled=?,
            memory_char_limit=?,updated_at=?,default_runtime=?,identity_hash=? WHERE id=? AND deleted_at IS NULL",
        )
        .bind(&b.name)
        .bind(&b.role)
        .bind(&b.instructions)
        .bind(&b.working_style)
        .bind(&b.avatar_color)
        .bind(&b.default_model)
        .bind(
            b.default_tools
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(serde_json::to_string(&b.default_secret_keys).unwrap())
        .bind(&b.default_cwd)
        .bind(b.memory_enabled)
        .bind(b.memory_char_limit)
        .bind(b.updated_at)
        .bind(
            b.default_runtime
                .as_ref()
                .map(|v| serde_json::to_string(v).unwrap()),
        )
        .bind(&b.identity_hash)
        .bind(&b.id)
        .execute(&mut *tx)
        .await?;
        if identity_changed {
            let revision_id = uuid::Uuid::now_v7().to_string();
            sqlx::query("INSERT INTO kronbot_identity_revisions (id,kronbot_id,before_json,after_json,actor,created_at) VALUES (?,?,?,?,?,?)")
                .bind(&revision_id).bind(&b.id).bind(sqlx::types::Json(&before_identity))
                .bind(sqlx::types::Json(&after_identity)).bind(actor).bind(b.updated_at)
                .execute(&mut *tx).await?;
            sqlx::query("INSERT INTO audit_log (ts,action,principal,context_kind,detail,success) VALUES (?,'kronbot_identity_changed','local',?, ?,1)")
                .bind(b.updated_at).bind(match actor {
                    "gui" => "ui_edit",
                    _ => actor, // Validated above; cli, approval and template are distinct contexts.
                })
                .bind(serde_json::json!({"kronbot_id": b.id, "revision_id": revision_id, "actor": actor}).to_string())
                .execute(&mut *tx).await?;
        }
        dirs.ensure_kronbot(&b.id)?;
        let agent_path = dirs.kronbot_agent_path(&b.id);
        let old_agent = super::memory::read_optional(&agent_path)?;
        agent::write_agent_file(dirs, &b)?;
        if let Err(error) = tx.commit().await {
            if let Some(text) = old_agent {
                super::memory::safe_write(&agent_path, &text)?;
            } else {
                std::fs::remove_file(&agent_path)?;
            }
            return Err(error.into());
        }
        Ok(b)
    }

    pub async fn list_identity_revisions(
        &self,
        kronbot_id: &str,
    ) -> CoreResult<Vec<IdentityRevision>> {
        Ok(sqlx::query_as("SELECT * FROM kronbot_identity_revisions WHERE kronbot_id=? ORDER BY created_at DESC,id DESC")
            .bind(kronbot_id).fetch_all(&self.pool).await?)
    }

    pub async fn soft_delete_kronbot(&self, id: &str) -> CoreResult<()> {
        let b = self.get_kronbot(id).await?;
        let now = chrono::Utc::now().timestamp_millis();
        sqlx::query("UPDATE kronbots SET deleted_at=?,updated_at=? WHERE id=?")
            .bind(now)
            .bind(now)
            .bind(&b.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db::Repo, paths::Dirs, CoreError};
    fn dirs(root: &std::path::Path) -> Dirs {
        Dirs {
            data: root.into(),
            prompts: root.join("prompts"),
            logs: root.join("logs"),
            runs: root.join("runs"),
            backups: root.join("backups"),
            kronbots: root.join("kronbots"),
        }
    }
    fn new(name: &str) -> NewKronbot {
        NewKronbot {
            name: name.into(),
            role: "Writer".into(),
            instructions: "Write.".into(),
            working_style: "Brief.".into(),
            default_runtime: None,
            default_model: Some("haiku".into()),
            default_tools: Some(vec!["Read".into()]),
            default_secret_keys: vec!["TOKEN".into()],
            default_cwd: Some("/tmp".into()),
            memory_enabled: None,
            memory_char_limit: None,
        }
    }
    #[tokio::test]
    async fn identity_change_writes_revision_and_hash() {
        use sha2::{Digest, Sha256};
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let mut b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        for patch in [
            KronbotPatch {
                name: Some("Renamed".into()),
                ..Default::default()
            },
            KronbotPatch {
                role: Some("New role".into()),
                ..Default::default()
            },
            KronbotPatch {
                instructions: Some("New instructions".into()),
                ..Default::default()
            },
            KronbotPatch {
                working_style: Some("New style".into()),
                ..Default::default()
            },
        ] {
            let before = serde_json::json!({"name": b.name, "role": b.role,
                "instructions": b.instructions, "working_style": b.working_style});
            b = r.update_kronbot(&d, &b.id, patch, "cli").await.unwrap();
            let rows: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT before_json,after_json,actor FROM kronbot_identity_revisions WHERE kronbot_id=? ORDER BY created_at DESC,id DESC")
                .bind(&b.id).fetch_all(&r.pool).await.unwrap();
            assert!(!rows.is_empty(), "identity change must write a revision");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&rows[0].0).unwrap(),
                before
            );
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&rows[0].1).unwrap(),
                serde_json::json!({"name": b.name, "role": b.role,
                    "instructions": b.instructions, "working_style": b.working_style})
            );
            assert_eq!(rows[0].2, "cli");
            let text = agent::render_agent_md(&b);
            assert_eq!(
                b.identity_hash,
                Some(format!("{:x}", Sha256::digest(text.as_bytes())))
            );
            assert_eq!(
                std::fs::read_to_string(d.kronbot_agent_path(&b.id)).unwrap(),
                text
            );
        }
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM kronbot_identity_revisions")
            .fetch_one(&r.pool)
            .await
            .unwrap();
        assert_eq!(count.0, 4);
        let revisions = r.list_identity_revisions(&b.id).await.unwrap();
        assert_eq!(revisions.len(), 4);
        assert_eq!(revisions[0].after, identity(&b));
        assert!(revisions
            .windows(2)
            .all(|pair| pair[0].created_at >= pair[1].created_at));
        let audit_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM audit_log WHERE action='kronbot_identity_changed'",
        )
        .fetch_one(&r.pool)
        .await
        .unwrap();
        assert_eq!(audit_count.0, 4);
    }

    #[tokio::test]
    async fn non_identity_update_writes_no_identity_revision() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        let b = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    instructions: Some("Pinned identity".into()),
                    ..Default::default()
                },
                "cli",
            )
            .await
            .unwrap();
        assert!(b.identity_hash.is_some());
        let revisions =
            serde_json::to_value(r.list_identity_revisions(&b.id).await.unwrap()).unwrap();
        let changed = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    name: Some(b.name.clone()),
                    memory_enabled: Some(false),
                    memory_char_limit: Some(500),
                    avatar_color: Some("#00707A".into()),
                    ..Default::default()
                },
                "cli",
            )
            .await
            .unwrap();
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM kronbot_identity_revisions")
            .fetch_one(&r.pool)
            .await
            .unwrap();
        assert_eq!(count.0, 1);
        assert_eq!(changed.identity_hash, b.identity_hash);
        assert_eq!(
            serde_json::to_value(r.list_identity_revisions(&b.id).await.unwrap()).unwrap(),
            revisions
        );
    }

    #[tokio::test]
    async fn agent_settings_refresh_existing_pin_without_identity_revision() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        let b = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    instructions: Some("New identity".into()),
                    ..Default::default()
                },
                "gui",
            )
            .await
            .unwrap();
        let changed = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    default_model: Some(Some("sonnet".into())),
                    default_tools: Some(Some(vec!["Read".into(), "Bash".into()])),
                    ..Default::default()
                },
                "gui",
            )
            .await
            .unwrap();
        assert_eq!(r.list_identity_revisions(&b.id).await.unwrap().len(), 1);
        assert_eq!(
            changed.identity_hash,
            Some(format!(
                "{:x}",
                Sha256::digest(agent::render_agent_md(&changed).as_bytes())
            ))
        );
    }

    #[tokio::test]
    async fn failed_identity_update_keeps_row_revision_hash_and_agent() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        let b = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    instructions: Some("Pinned identity".into()),
                    ..Default::default()
                },
                "cli",
            )
            .await
            .unwrap();
        assert!(b.identity_hash.is_some());
        let revisions =
            serde_json::to_value(r.list_identity_revisions(&b.id).await.unwrap()).unwrap();
        let audits: Vec<(i64, String)> =
            sqlx::query_as("SELECT id,detail FROM audit_log ORDER BY id")
                .fetch_all(&r.pool)
                .await
                .unwrap();
        let path = d.kronbot_agent_path(&b.id);
        let original = std::fs::read_to_string(&path).unwrap();
        let patch = || KronbotPatch {
            instructions: Some("Changed".into()),
            ..Default::default()
        };
        assert!(matches!(r.update_kronbot(&d, &b.id, patch(), "bot").await,
            Err(CoreError::Validation { field, .. }) if field == "actor"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(r.update_kronbot(&d, &b.id, patch(), "cli").await.is_err());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, &original).unwrap();

        // The trigger succeeds during UPDATE. Only COMMIT checks this deferred FK,
        // after write_agent_file has replaced agent.md with the attempted identity.
        sqlx::raw_sql(
            "CREATE TABLE commit_parent(id TEXT PRIMARY KEY);
            CREATE TABLE commit_child(parent_id TEXT REFERENCES commit_parent(id)
                DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_identity_commit AFTER UPDATE OF instructions ON kronbots
            BEGIN INSERT INTO commit_child(parent_id) VALUES ('missing'); END;",
        )
        .execute(&r.pool)
        .await
        .unwrap();
        let error = r
            .update_kronbot(&d, &b.id, patch(), "cli")
            .await
            .unwrap_err();
        assert!(
            matches!(error, CoreError::Db(sqlx::Error::Database(ref error))
            if error.is_foreign_key_violation()),
            "expected deferred COMMIT failure: {error:?}"
        );
        assert_eq!(r.get_kronbot(&b.id).await.unwrap(), b);
        assert_eq!(
            r.get_kronbot(&b.id).await.unwrap().identity_hash,
            b.identity_hash
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        assert_eq!(
            serde_json::to_value(r.list_identity_revisions(&b.id).await.unwrap()).unwrap(),
            revisions
        );
        let after_audits: Vec<(i64, String)> =
            sqlx::query_as("SELECT id,detail FROM audit_log ORDER BY id")
                .fetch_all(&r.pool)
                .await
                .unwrap();
        assert_eq!(after_audits, audits);
        let deferred_rows: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM commit_child")
            .fetch_one(&r.pool)
            .await
            .unwrap();
        assert_eq!(deferred_rows.0, 0);
    }

    #[tokio::test]
    async fn identity_audit_context_matches_each_actor() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        for (actor, kind) in [
            ("cli", "cli"),
            ("gui", "ui_edit"),
            ("approval", "approval"),
            ("template", "template"),
        ] {
            r.update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    instructions: Some(format!("Identity from {actor}")),
                    ..Default::default()
                },
                actor,
            )
            .await
            .unwrap();
            let (context, detail): (String, String) = sqlx::query_as(
                "SELECT context_kind,detail FROM audit_log WHERE action='kronbot_identity_changed' ORDER BY id DESC LIMIT 1")
                .fetch_one(&r.pool).await.unwrap();
            assert_eq!(context, kind, "actor {actor}");
            let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
            assert_eq!(detail["actor"], actor);
            assert_eq!(detail["kronbot_id"], b.id);
            let revisions = r.list_identity_revisions(&b.id).await.unwrap();
            assert_eq!(detail["revision_id"], revisions[0].id);
            assert_eq!(revisions[0].actor, actor);
            // Every persisted kind must also be recognised by the typed taxonomy.
            let context_value = match actor {
                "cli" => serde_json::json!({"kind": context, "agent": actor}),
                "gui" => serde_json::json!({"kind": context, "session_id": uuid::Uuid::nil()}),
                _ => serde_json::json!({"kind": context}),
            };
            let typed: crate::audit::AuditContext = serde_json::from_value(context_value).unwrap();
            assert_eq!(typed.kind_str(), kind);
        }
    }

    #[tokio::test]
    async fn kronbot_default_runtime_roundtrip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        #[cfg(feature = "codex")]
        let runtime = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Codex,
            codex_profile: Some("qwen".into()),
            local_provider: Some(crate::runtime::LocalProvider::Ollama),
        };
        #[cfg(not(feature = "codex"))]
        let runtime = crate::runtime::RuntimeSpec::ollama();
        let mut input = new("Writer");
        input.default_runtime = Some(runtime.clone());
        input.default_model = Some("qwen3:4b".into());
        let b = r.create_kronbot(&d, input).await.unwrap();
        assert_eq!(b.default_runtime, Some(runtime.clone()));
        assert_eq!(r.get_kronbot(&b.id).await.unwrap(), b);
        for (patch, expected) in [
            (None, Some(runtime.clone())),
            (Some(None), None),
            (Some(Some(runtime.clone())), Some(runtime)),
        ] {
            let b = r
                .update_kronbot(
                    &d,
                    &b.id,
                    KronbotPatch {
                        default_runtime: patch,
                        ..Default::default()
                    },
                    "cli",
                )
                .await
                .unwrap();
            assert_eq!(b.default_runtime, expected);
            assert_eq!(r.list_kronbots().await.unwrap(), vec![b]);
        }
    }
    #[tokio::test]
    async fn model_starting_with_dash_rejected() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        for model in ["--dangerously-bypass-approvals-and-sandbox", "gpt 5"] {
            let mut input = new("Invalid");
            input.default_model = Some(model.into());
            assert!(
                matches!(r.create_kronbot(&d, input).await, Err(CoreError::Validation {field,..}) if field == "default_model")
            );
            assert!(
                matches!(r.update_kronbot(&d, &b.id, KronbotPatch {default_model: Some(Some(model.into())), ..Default::default()}, "cli").await, Err(CoreError::Validation {field,..}) if field == "default_model")
            );
        }
        let bad = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini),
            codex_profile: Some("bad".into()),
            local_provider: None,
        };
        let mut input = new("Invalid");
        input.default_runtime = Some(bad.clone());
        assert!(
            matches!(r.create_kronbot(&d, input).await, Err(CoreError::Validation {field,..}) if field == "runtime")
        );
        assert!(
            matches!(r.update_kronbot(&d, &b.id, KronbotPatch {default_runtime: Some(Some(bad)), ..Default::default()}, "cli").await, Err(CoreError::Validation {field,..}) if field == "runtime")
        );
    }
    #[tokio::test]
    async fn local_bot_needs_default_model() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let refused = |res: CoreResult<Kronbot>| match res {
            Err(CoreError::Validation { field, message }) => {
                assert_eq!(field, "default_model");
                assert_eq!(message, "A local model needs a model name");
            }
            other => panic!("expected a default_model refusal, got {other:?}"),
        };
        let mut input = new("Local");
        input.default_runtime = Some(crate::runtime::RuntimeSpec::ollama());
        input.default_model = None;
        refused(r.create_kronbot(&d, input.clone()).await);
        input.default_model = Some(String::new());
        refused(r.create_kronbot(&d, input.clone()).await);
        input.default_model = Some("qwen3:4b".into());
        let b = r.create_kronbot(&d, input).await.unwrap();
        // Clearing the model of a local bot is refused too.
        refused(
            r.update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    default_model: Some(None),
                    ..Default::default()
                },
                "cli",
            )
            .await,
        );
        // A subscription bot without a model switching to local is refused.
        let plain = r.create_kronbot(&d, new("Plain")).await.unwrap();
        refused(
            r.update_kronbot(
                &d,
                &plain.id,
                KronbotPatch {
                    default_runtime: Some(Some(crate::runtime::RuntimeSpec::ollama())),
                    default_model: Some(None),
                    ..Default::default()
                },
                "cli",
            )
            .await,
        );
    }
    #[tokio::test]
    async fn retired_bot_loads_and_keeps_non_runtime_edits() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Old")).await.unwrap();
        sqlx::query("UPDATE kronbots SET default_runtime=? WHERE id=?")
            .bind(r#"{"kind":"gemini"}"#)
            .bind(&b.id)
            .execute(&r.pool)
            .await
            .unwrap();
        let b = r.get_kronbot(&b.id).await.unwrap();
        assert_eq!(
            b.default_runtime.as_ref().unwrap().kind,
            crate::runtime::RuntimeKind::Retired(crate::runtime::RetiredRuntime::Gemini)
        );
        assert_eq!(r.list_kronbots().await.unwrap().len(), 1);
        r.update_kronbot(
            &d,
            &b.id,
            KronbotPatch {
                role: Some("Still here".into()),
                ..Default::default()
            },
            "cli",
        )
        .await
        .unwrap();
        // Saving the runtime again needs a supported choice.
        assert!(
            matches!(r.update_kronbot(&d, &b.id, KronbotPatch {default_model: Some(Some("x".into())), ..Default::default()}, "cli").await, Err(CoreError::Validation {field, message}) if field == "runtime" && message == "Gemini is no longer supported")
        );
    }
    #[tokio::test]
    async fn create_get_list_roundtrip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        assert_eq!(b, r.get_kronbot(&b.id).await.unwrap());
        assert_eq!(b, r.get_kronbot("writer").await.unwrap());
        assert_eq!(r.list_kronbots().await.unwrap(), vec![b.clone()]);
        assert!(b.memory_enabled);
        assert_eq!(b.memory_char_limit, 4000);
        assert_eq!(b.default_tools, Some(vec!["Read".into()]));
        assert_eq!(b.default_secret_keys, vec!["TOKEN"]);
        assert_eq!(
            std::fs::read_to_string(d.kronbot_agent_path(&b.id)).unwrap(),
            crate::kronbot::agent::render_agent_md(&b)
        );
        let changed = r
            .update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    name: Some("Renamed".into()),
                    instructions: Some("New instructions".into()),
                    default_runtime: None,
                    default_model: Some(None),
                    default_tools: Some(None),
                    default_cwd: Some(None),
                    memory_enabled: Some(false),
                    memory_char_limit: Some(500),
                    ..Default::default()
                },
                "cli",
            )
            .await
            .unwrap();
        assert_eq!(changed.name, "Renamed");
        assert_eq!(changed.default_model, None);
        assert_eq!(changed.default_tools, None);
        assert_eq!(changed.default_cwd, None);
        assert!(!changed.memory_enabled);
        assert!(std::fs::read_to_string(d.kronbot_agent_path(&b.id))
            .unwrap()
            .contains("New instructions"));
    }
    #[tokio::test]
    async fn new_bot_gets_standard_policy() {
        use crate::memory::trust::TrustPolicy;
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        // The second create takes the slug retry path.
        let a = r.create_kronbot(&d, new("Writer")).await.unwrap();
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        for id in [&a.id, &b.id] {
            let stored: String =
                sqlx::query_scalar("SELECT memory_trust_policy FROM kronbots WHERE id = ?1")
                    .bind(id)
                    .fetch_one(&r.pool)
                    .await
                    .unwrap();
            assert_eq!(stored, "standard");
            assert_eq!(
                r.memory_settings(id).await.unwrap().trust_policy,
                TrustPolicy::Standard
            );
        }
        // An explicit strict sticks.
        r.set_trust_policy(&a.id, TrustPolicy::Strict)
            .await
            .unwrap();
        assert_eq!(
            r.memory_settings(&a.id).await.unwrap().trust_policy,
            TrustPolicy::Strict
        );
        assert_eq!(
            r.memory_settings(&b.id).await.unwrap().trust_policy,
            TrustPolicy::Standard
        );
    }
    #[tokio::test]
    async fn slug_is_unique_and_never_empty() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        for (name, slug) in [
            ("Threads Writer!!", "threads-writer"),
            ("threads writer", "threads-writer-2"),
            ("🔥🔥", "kronbot"),
        ] {
            assert_eq!(r.create_kronbot(&d, new(name)).await.unwrap().slug, slug);
        }
        assert_eq!(slugify("  A---B__C  "), "a-b-c");
        assert_eq!(slugify(""), "kronbot");
    }
    #[test]
    fn avatar_color_is_stable_and_in_palette() {
        assert_eq!(avatar_color_for("writer"), avatar_color_for("writer"));
        assert!([
            "#CC3300", "#2E4A6E", "#3F7A55", "#8A5A00", "#6B3FA0", "#00707A", "#A0306B", "#4A4A4A"
        ]
        .contains(&avatar_color_for("writer")));
        // SHA256("abc")[0] = 0xba; 186 % 8 = 2.
        assert_eq!(avatar_color_for("abc"), "#3F7A55");
    }
    #[tokio::test]
    async fn rejects_empty_name() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        for name in ["", "   ", &"a".repeat(61)] {
            assert!(
                matches!(r.create_kronbot(&d, new(name)).await.unwrap_err(), CoreError::Validation {field,..} if field=="name")
            );
        }
    }
    #[tokio::test]
    async fn rejects_memory_limit_out_of_range() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        for n in [499, 20001] {
            let mut input = new("Writer");
            input.memory_char_limit = Some(n);
            assert!(
                matches!(r.create_kronbot(&d, input).await.unwrap_err(), CoreError::Validation {field,..} if field=="memory_char_limit")
            );
        }
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        assert!(matches!(
            r.update_kronbot(
                &d,
                &b.id,
                KronbotPatch {
                    memory_char_limit: Some(0),
                    ..Default::default()
                },
                "cli"
            )
            .await
            .unwrap_err(),
            CoreError::Validation { .. }
        ));
    }
    #[tokio::test]
    async fn soft_delete_frees_slug() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        r.soft_delete_kronbot(&b.id).await.unwrap();
        assert!(r.get_kronbot(&b.id).await.is_err());
        assert!(r.list_kronbots().await.unwrap().is_empty());
        assert_eq!(
            r.create_kronbot(&d, new("Writer")).await.unwrap().slug,
            b.slug
        );
    }
    #[tokio::test]
    async fn job_kronbot_id_patch_roundtrip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let b = r.create_kronbot(&d, new("Writer")).await.unwrap();
        let job = r
            .create_job(
                &d,
                crate::job::NewJob {
                    env_mode: None,
                    name: "job".into(),
                    cron: "* * * * *".into(),
                    prompt_body: "hi".into(),
                    enabled: true,
                    model: None,
                    cwd: None,
                    allowed_tools: None,
                    mcp: None,
                    env: None,
                    timeout_sec: None,
                    dangerously_skip_permissions: false,
                    post_run_hook: None,
                    secret_keys: vec![],
                    run_once: false,
                    kronbot_id: None,
                    runtime: None,
                    ask_first: None,
                    boxed: None,
                    box_folders: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(job.kronbot_id, None);
        for value in [Some(Some(b.id.clone())), None, Some(None)] {
            let j = r
                .update_job(
                    &d,
                    &job.id,
                    crate::job::JobPatch {
                        kronbot_id: value.clone(),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(j.kronbot_id, value.unwrap_or(Some(b.id.clone())));
            assert_eq!(r.get_job_by_name("job").await.unwrap().unwrap(), j);
            assert_eq!(r.list_jobs(false).await.unwrap(), vec![j.clone()]);
            assert_eq!(r.list_jobs(true).await.unwrap(), vec![j]);
        }
        r.update_job(
            &d,
            &job.id,
            crate::job::JobPatch {
                kronbot_id: Some(Some(b.id.clone())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        r.soft_delete_kronbot(&b.id).await.unwrap();
        assert_eq!(r.get_job(&job.id).await.unwrap().kronbot_id, Some(b.id));
    }
}
