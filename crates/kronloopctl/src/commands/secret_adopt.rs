//! `kronloopctl secret adopt <JOB>|--all`: move secret-named values out of
//! `jobs.env` into the store in use. Values are never printed.
use super::resolve::job_by_ident;
use super::secret::{audited, confirm};
use super::secret_env;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::{Job, JobPatch};
use kronloop_core::secrets::{self, SecretBackend};

/// One job's outcome.
#[derive(Debug, Default, serde::Serialize)]
struct Outcome {
    job: String,
    moved: Vec<String>,
    /// `(name, why)`: left in the job's environment.
    kept: Vec<Kept>,
    /// Set when a store write failed; the job is unchanged.
    error: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct Kept {
    name: String,
    reason: String,
}

pub async fn run(
    rt: &Runtime,
    ident: Option<&str>,
    all: bool,
    yes: bool,
    json: bool,
) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("adopting secrets")?;
    let jobs: Vec<Job> = match (ident, all) {
        (Some(ident), false) => vec![job_by_ident(&rt.repo, ident).await?],
        (None, true) => rt.repo.list_jobs(false).await?,
        _ => {
            return Err(anyhow::Error::new(UsageError::new(
                "name one job or pass --all",
            )))
        }
    };

    // The plan: per job, the secret-named keys that hold a value.
    let mut plan: Vec<(Job, Vec<String>)> = Vec::new();
    for job in jobs.into_iter().filter(|j| j.deleted_at.is_none()) {
        let names = secret_env::names(rt, &job).await?;
        let keys: Vec<String> = secret_env::plain_values(&job, &names)
            .into_iter()
            .map(|(k, _)| k.to_string())
            .collect();
        if !keys.is_empty() {
            plan.push((job, keys));
        }
    }

    let kind = secrets::store_kind(&rt.repo).await?;
    if plan.is_empty() {
        if json {
            println!(
                "{}",
                serde_json::json!({ "store": kind.as_str(), "jobs": [] })
            );
        } else {
            println!("no secret values in the jobs' environment; nothing to move");
        }
        return Ok(());
    }

    eprintln!(
        "Move secret values from the jobs' environment to the {}:",
        super::secret::describe(kind, rt)
    );
    for (job, keys) in &plan {
        eprintln!("  {}: {}", job.name, keys.join(", "));
    }
    if !yes && !confirm("Continue?")? {
        return Err(anyhow::Error::new(UsageError::new(
            "refusing to move secrets without --yes",
        )));
    }

    let backend = audited(rt).await?;
    let mut outcomes = Vec::new();
    for (job, keys) in &plan {
        outcomes.push(adopt_one(rt, &backend, job, keys).await?);
    }

    let failed = outcomes.iter().filter(|o| o.error.is_some()).count();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "store": kind.as_str(),
                "jobs": outcomes,
            }))?
        );
    } else {
        for o in &outcomes {
            if let Some(error) = &o.error {
                println!("{}: unchanged, the store write failed: {error}", o.job);
                continue;
            }
            for name in &o.moved {
                println!("moved {name} from {} to the {}", o.job, kind.name());
            }
            for k in &o.kept {
                println!("kept {} in {}'s environment: {}", k.name, o.job, k.reason);
            }
        }
    }
    if failed > 0 {
        anyhow::bail!(
            "{failed} job{} left unchanged because the store write failed",
            if failed == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

/// Write `keys` of `job` to the store, then drop them from its `env` and add
/// them to its `secret_keys` (one job update, one audit row). A failed store
/// write leaves the job as it was.
async fn adopt_one(
    rt: &Runtime,
    backend: &dyn SecretBackend,
    job: &Job,
    keys: &[String],
) -> anyhow::Result<Outcome> {
    let mut out = Outcome {
        job: job.name.clone(),
        ..Default::default()
    };
    let env = job.env.clone().unwrap_or_default();
    for key in keys {
        let Some(value) = env.get(key) else { continue };
        // Never overwrite a different value: another job (or the owner) may
        // rely on the one in the store.
        match backend.get_with_context(key, &rt.ctx) {
            Ok(Some(current)) if current != *value => {
                out.kept.push(Kept {
                    name: key.clone(),
                    reason: format!(
                        "the store already holds a different value; remove it from the job's \
                         environment yourself, or set the store's value with \
                         `kronloopctl secret set {key}`"
                    ),
                });
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                out.error = Some(format!("{key}: {e}"));
                out.moved.clear();
                out.kept.clear();
                return Ok(out);
            }
        }
        if let Err(e) = secrets::store_secret(backend, &rt.repo, key, value, &rt.ctx).await {
            out.error = Some(format!("{key}: {e}"));
            out.moved.clear();
            out.kept.clear();
            return Ok(out);
        }
        out.moved.push(key.clone());
    }
    if out.moved.is_empty() {
        return Ok(out);
    }

    let mut new_env = env.clone();
    for key in &out.moved {
        new_env.remove(key);
    }
    let mut secret_keys = job.secret_keys.clone();
    for key in &out.moved {
        if !secret_keys.contains(key) {
            secret_keys.push(key.clone());
        }
    }
    let mut fields = vec!["env"];
    let mut patch = JobPatch {
        env: Some((!new_env.is_empty()).then_some(new_env)),
        ..Default::default()
    };
    if secret_keys != job.secret_keys {
        patch.secret_keys = Some(secret_keys);
        fields.push("secret_keys");
    }
    let updated = rt.repo.update_job(&rt.dirs, &job.id, patch).await?;
    job_events::emit_job_update(&*rt.audit_sink, &updated.id, &fields, &rt.ctx);
    job_events::emit_allow_list_change_if_changed(
        &*rt.audit_sink,
        &updated.id,
        &job.secret_keys,
        &updated.secret_keys,
        &rt.ctx,
    );
    Ok(out)
}
