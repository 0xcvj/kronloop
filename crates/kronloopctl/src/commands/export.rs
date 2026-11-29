//! `kronloopctl export`: jobs and the Kronbots they use, to a 0600 JSON file.
use super::resolve::job_by_ident;
use super::transfer::{self, ExportFile, ExportJob, ExportKronbot, Source};
use crate::cli::ExportArgs;
use crate::runtime::Runtime;
use kronloop_core::job::{Job, JobKind};
use kronloop_core::kronbot::Kronbot;
use std::collections::{BTreeMap, BTreeSet};

pub async fn run(rt: &Runtime, args: ExportArgs) -> anyhow::Result<()> {
    let known: BTreeSet<String> = rt
        .repo
        .list_known_secret_names()
        .await?
        .into_iter()
        .collect();
    // Everything left out, one line each (stderr); any of them → exit 1.
    let mut left_out: Vec<String> = Vec::new();

    let jobs: Vec<Job> = if args.jobs.is_empty() {
        rt.repo
            .list_jobs(false)
            .await?
            .into_iter()
            .filter(|j| j.kind == JobKind::User)
            .collect()
    } else {
        let mut picked: Vec<Job> = Vec::new();
        for ident in &args.jobs {
            match job_by_ident(&rt.repo, ident).await {
                Ok(j) if j.kind != JobKind::User => {
                    left_out.push(format!("job {}: a system job, not exported", j.name));
                }
                Ok(j) => {
                    if !picked.iter().any(|p| p.id == j.id) {
                        picked.push(j);
                    }
                }
                Err(_) => left_out.push(format!("job {ident}: no job with this name or id")),
            }
        }
        picked
    };
    let jobs: Vec<Job> = jobs
        .into_iter()
        .filter(|j| !args.enabled_only || j.enabled)
        .collect();

    // Kronbots in export order, and layout 2 bots refused with their jobs.
    let mut bots: Vec<Kronbot> = Vec::new();
    let mut refused: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for slug in &args.kronbots {
        match rt.repo.get_kronbot(slug).await {
            Ok(b) if b.memory_layout != 1 => {
                refused.entry(b.slug.clone()).or_default();
            }
            Ok(b) => add_bot(&mut bots, b),
            Err(_) => left_out.push(format!("Kronbot {slug}: no Kronbot with this slug")),
        }
    }

    let mut out_jobs: Vec<ExportJob> = Vec::new();
    for job in &jobs {
        let bot = match job.kronbot_id.as_deref() {
            None => None,
            Some(id) => match rt.repo.get_kronbot(id).await {
                Ok(b) if b.memory_layout != 1 => {
                    refused
                        .entry(b.slug.clone())
                        .or_default()
                        .push(job.name.clone());
                    continue;
                }
                Ok(b) => Some(b),
                Err(_) => {
                    left_out.push(format!(
                        "job {}: its Kronbot no longer exists; not exported",
                        job.name
                    ));
                    continue;
                }
            },
        };
        let prompt = match std::fs::read_to_string(&job.prompt_path) {
            Ok(p) => p,
            Err(e) => {
                left_out.push(format!(
                    "job {}: prompt file {} can't be read ({e}); not exported",
                    job.name, job.prompt_path
                ));
                continue;
            }
        };
        let mut secret_names: BTreeSet<&str> = known.iter().map(String::as_str).collect();
        secret_names.extend(job.secret_keys.iter().map(String::as_str));
        if let Some(b) = &bot {
            secret_names.extend(b.default_secret_keys.iter().map(String::as_str));
        }
        let (env, dropped) = split_env(job.env.as_ref(), &secret_names);
        if !dropped.is_empty() {
            eprintln!(
                "dropped {} secret-named env value{} from {} ({}); set {} with `kronloopctl secret set NAME`",
                dropped.len(),
                if dropped.len() == 1 { "" } else { "s" },
                job.name,
                dropped.join(", "),
                if dropped.len() == 1 { "it" } else { "them" },
            );
        }
        out_jobs.push(ExportJob {
            kind: job.kind,
            memory_access: job.memory_access,
            env_mode: job.env_mode,
            name: job.name.clone(),
            cron: job.cron.clone(),
            enabled: job.enabled,
            runtime: job.runtime.clone(),
            model: job.model.clone(),
            cwd: job.cwd.clone(),
            allowed_tools: job.allowed_tools.clone(),
            mcp: job.mcp.clone(),
            env,
            timeout_sec: job.timeout_sec,
            dangerously_skip_permissions: job.dangerously_skip_permissions,
            post_run_hook: job.post_run_hook.clone(),
            secret_keys: job.secret_keys.clone(),
            run_once: job.run_once,
            ask_first: job.ask_first,
            boxed: job.boxed,
            box_folders: job.box_folders.clone(),
            references: references(job, &prompt),
            prompt,
            kronbot: bot.as_ref().map(|b| b.slug.clone()),
        });
        if let Some(b) = bot {
            add_bot(&mut bots, b);
        }
    }

    for (slug, names) in &refused {
        let jobs = if names.is_empty() {
            String::new()
        } else {
            format!("; its jobs are left out too: {}", names.join(", "))
        };
        left_out.push(format!(
            "Kronbot {slug} uses layout 2 memory, and layout 2 Kronbots can't be moved yet{jobs}"
        ));
    }

    let mut out_bots: Vec<ExportKronbot> = Vec::new();
    for b in &bots {
        let trust_policy = rt.repo.memory_settings(&b.id).await?.trust_policy;
        out_bots.push(ExportKronbot {
            slug: b.slug.clone(),
            name: b.name.clone(),
            role: b.role.clone(),
            instructions: b.instructions.clone(),
            working_style: b.working_style.clone(),
            default_runtime: b.default_runtime.clone(),
            default_model: b.default_model.clone(),
            default_tools: b.default_tools.clone(),
            default_secret_keys: b.default_secret_keys.clone(),
            default_cwd: b.default_cwd.clone(),
            memory_enabled: b.memory_enabled,
            memory_char_limit: b.memory_char_limit,
            trust_policy: trust_policy.as_str().to_string(),
            memory: kronloop_core::kronbot::memory::read_memory(&rt.dirs, &b.id)?,
        });
    }

    let file = ExportFile {
        format: transfer::FORMAT.into(),
        version: transfer::VERSION,
        kronloop: env!("CARGO_PKG_VERSION").into(),
        exported_at: chrono::Utc::now().timestamp(),
        source: Source {
            os: std::env::consts::OS.into(),
            home: transfer::home(),
            host: transfer::host_name(),
            timezone: transfer::local_timezone(),
        },
        kronbots: out_bots,
        jobs: out_jobs,
    };
    let text = serde_json::to_string_pretty(&file)?;
    transfer::write_private(&args.output, &text, args.force)?;

    for line in &left_out {
        eprintln!("left out: {line}");
    }
    println!(
        "exported {} job{} and {} Kronbot{} to {}",
        file.jobs.len(),
        if file.jobs.len() == 1 { "" } else { "s" },
        file.kronbots.len(),
        if file.kronbots.len() == 1 { "" } else { "s" },
        args.output.display()
    );
    println!("the file holds no secret values; import it with `kronloopctl import <FILE>`");
    if !left_out.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

fn add_bot(bots: &mut Vec<Kronbot>, b: Kronbot) {
    if !bots.iter().any(|x| x.id == b.id) {
        bots.push(b);
    }
}

/// `env` without the secret-named keys, and the dropped names.
fn split_env(
    env: Option<&BTreeMap<String, String>>,
    secret_names: &BTreeSet<&str>,
) -> (Option<BTreeMap<String, String>>, Vec<String>) {
    let Some(env) = env else {
        return (None, Vec::new());
    };
    let mut kept = BTreeMap::new();
    let mut dropped = Vec::new();
    for (k, v) in env {
        if secret_names.contains(k.as_str()) {
            dropped.push(k.clone());
        } else {
            kept.insert(k.clone(), v.clone());
        }
    }
    (Some(kept), dropped)
}

/// The paths a job needs: `cwd`, `post_run_hook` (not the generated run-once
/// wrapper: import writes a new one), `box_folders`, and paths in the prompt.
fn references(job: &Job, prompt: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |p: &str| {
        if !p.is_empty() && !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    };
    if let Some(cwd) = &job.cwd {
        push(cwd);
    }
    if let Some(hook) = &job.post_run_hook {
        if !job.run_once {
            push(hook);
        }
    }
    for folder in &job.box_folders {
        push(folder);
    }
    for p in transfer::prompt_paths(prompt) {
        push(&p);
    }
    out
}
