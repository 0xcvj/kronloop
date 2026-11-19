use super::{agent, avatar_color_for, slugify, validate, Kronbot, KronbotPatch, NewKronbot};
use crate::{db::Repo, paths::Dirs, CoreResult};

impl Repo {
    pub async fn create_kronbot(&self, dirs: &Dirs, new: NewKronbot) -> CoreResult<Kronbot> {
        if let Some(runtime) = &new.default_runtime {
            crate::runtime::validate_runtime(runtime)?;
        }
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
                 memory_char_limit,created_at,updated_at,default_runtime) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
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
            .bind(new.default_runtime.as_ref().map(|v| serde_json::to_string(v).unwrap()))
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
    ) -> CoreResult<Kronbot> {
        let mut b = self.get_kronbot(id).await?;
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
        if let Some(runtime) = &b.default_runtime {
            crate::runtime::validate_runtime(runtime)?;
        }
        if let Some(model) = &b.default_model {
            crate::runtime::validate_model("default_model", model)?;
        }
        b.updated_at = chrono::Utc::now().timestamp_millis();
        sqlx::query(
            "UPDATE kronbots SET name=?,role=?,instructions=?,working_style=?,avatar_color=?,
            default_model=?,default_tools=?,default_secret_keys=?,default_cwd=?,memory_enabled=?,
            memory_char_limit=?,updated_at=?,default_runtime=? WHERE id=? AND deleted_at IS NULL",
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
        .bind(&b.id)
        .execute(&self.pool)
        .await?;
        dirs.ensure_kronbot(&b.id)?;
        agent::write_agent_file(dirs, &b)?;
        self.get_kronbot(&b.id).await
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
    async fn kronbot_default_runtime_roundtrip() {
        let r = Repo::open_in_memory().await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        let runtime = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Codex,
            codex_profile: Some("qwen".into()),
            local_provider: Some(crate::runtime::LocalProvider::Ollama),
        };
        let mut input = new("Writer");
        input.default_runtime = Some(runtime.clone());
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
                matches!(r.update_kronbot(&d, &b.id, KronbotPatch {default_model: Some(Some(model.into())), ..Default::default()}).await, Err(CoreError::Validation {field,..}) if field == "default_model")
            );
        }
        let bad = crate::runtime::RuntimeSpec {
            kind: crate::runtime::RuntimeKind::Gemini,
            codex_profile: Some("bad".into()),
            local_provider: None,
        };
        let mut input = new("Invalid");
        input.default_runtime = Some(bad.clone());
        assert!(
            matches!(r.create_kronbot(&d, input).await, Err(CoreError::Validation {field,..}) if field == "runtime")
        );
        assert!(
            matches!(r.update_kronbot(&d, &b.id, KronbotPatch {default_runtime: Some(Some(bad)), ..Default::default()}).await, Err(CoreError::Validation {field,..}) if field == "runtime")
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
                }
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
