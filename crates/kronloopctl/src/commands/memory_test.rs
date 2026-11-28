//! `memory test import | export | draft | run | history | list | add | edit
//! | retire` (plan Task 22, spec §7.7). The steps live in `memory_ops`,
//! shared with the desktop; `draft` is CLI only.
use super::memory_common::{owner_only, print_json, time};
use crate::cli::{QuestionArgs, TestCmd, TestDraft, TestImport};
use crate::exit::UsageError;
use crate::memory_ops::{self, Audit, QuestionInput};
use crate::runtime::Runtime;
use kronloop_core::job::EnvMode;
use kronloop_core::kronbot::invocation::{build_upkeep_invocation_with, UpkeepInput, UpkeepKind};
use kronloop_core::memory::test::{parse_question_file, Question};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn audit(rt: &Runtime) -> Audit<'_> {
    Audit {
        sink: &*rt.audit_sink,
        ctx: &rt.ctx,
    }
}

fn input(q: QuestionArgs) -> QuestionInput {
    QuestionInput {
        category: q.category,
        lang: q.lang,
        question: q.question,
        answer: q.answer,
        must_contain: q.must_contain,
        sources: q.sources,
    }
}

fn print_question(q: &Question) {
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        q.id,
        q.category.as_str(),
        q.origin.as_str(),
        q.status,
        q.evidence_ids().join(","),
        q.text
    );
}

pub async fn run(rt: &Runtime, cmd: TestCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        TestCmd::Import(a) => import(rt, a, json).await,
        TestCmd::Export(a) => {
            let (path, n) = memory_ops::test_export(
                &rt.repo,
                &rt.dirs,
                &a.bot,
                a.out.as_deref(),
                kronloop_core::env_mode::in_run(),
                &audit(rt),
            )
            .await?;
            if json {
                return print_json(&serde_json::json!({ "path": path, "questions": n }));
            }
            println!("{n} owner questions written to {}", path.display());
            Ok(())
        }
        TestCmd::Draft(a) => draft(rt, a, json).await,
        TestCmd::Run(a) => {
            owner_only("running the memory test")?;
            if a.layer == 2 {
                return layer2(rt, &a.bot, json).await;
            }
            let r =
                memory_ops::test_run_layer1(&rt.repo, &rt.dirs, &a.bot, false, &audit(rt)).await?;
            if json {
                return print_json(&serde_json::to_value(&r)?);
            }
            println!("layer 1 run {}", r.run_id);
            println!(
                "score {:.1} (revert score {:.1})",
                r.weighted_score, r.revert_score
            );
            for (cat, (pass, total)) in &r.per_category {
                println!("{}\t{pass}/{total}", cat.as_str());
            }
            println!(
                "evidence intact {:.2}, on read path {:.2}, priming recall {:.2}, FTS recall@5 {:.2}",
                r.evidence_intact, r.on_read_path, r.priming_recall, r.fts_recall_at_5
            );
            for id in &r.owner_evidence_lost {
                println!("owner question lost its evidence\t{id}");
            }
            Ok(())
        }
        TestCmd::History(a) => {
            let runs =
                memory_ops::test_history(&rt.repo, &a.bot, 50, kronloop_core::env_mode::in_run())
                    .await?;
            if json {
                return print_json(&serde_json::to_value(&runs)?);
            }
            for r in &runs {
                let score = r
                    .weighted_score
                    .map(|s| format!("{s:.1}"))
                    .unwrap_or_else(|| "-".into());
                let mut cats: Vec<String> = Vec::new();
                if let Some(map) = r.per_category.as_object() {
                    for (cat, v) in map {
                        match (
                            v.get(0).and_then(|x| x.as_i64()),
                            v.get(1).and_then(|x| x.as_i64()),
                        ) {
                            (Some(p), Some(t)) => cats.push(format!("{cat} {p}/{t}")),
                            _ => cats.push(format!("{cat} {v}")),
                        }
                    }
                }
                println!(
                    "{}\t{}\t{}\tscore {}\t{}",
                    time(r.created_at),
                    r.phase,
                    r.id,
                    score,
                    cats.join(", ")
                );
            }
            Ok(())
        }
        TestCmd::List(a) => {
            let qs = memory_ops::test_list(
                &rt.repo,
                &a.bot,
                a.status.as_deref(),
                kronloop_core::env_mode::in_run(),
            )
            .await?;
            if json {
                return print_json(&serde_json::to_value(&qs)?);
            }
            qs.iter().for_each(print_question);
            Ok(())
        }
        TestCmd::Add(a) => {
            owner_only("adding a test question")?;
            let q = memory_ops::test_save_question(
                &rt.repo,
                &rt.dirs,
                &a.bot,
                None,
                &input(a.q),
                false,
                &audit(rt),
            )
            .await?;
            if json {
                return print_json(&serde_json::to_value(&q)?);
            }
            println!("added question {}", q.id);
            Ok(())
        }
        TestCmd::Edit(a) => {
            owner_only("editing a test question")?;
            let q = memory_ops::test_save_question(
                &rt.repo,
                &rt.dirs,
                &a.bot,
                Some(&a.id),
                &input(a.q),
                false,
                &audit(rt),
            )
            .await?;
            if json {
                return print_json(&serde_json::to_value(&q)?);
            }
            println!("question {} replaced by {} (old one retired)", a.id, q.id);
            Ok(())
        }
        TestCmd::Retire(a) => {
            owner_only("retiring a test question")?;
            let q = memory_ops::test_retire_question(&rt.repo, &a.bot, &a.id, false, &audit(rt))
                .await?;
            if json {
                return print_json(&serde_json::to_value(&q)?);
            }
            println!("retired question {}", q.id);
            Ok(())
        }
    }
}

/// `memory test run --layer 2`: starts layer 1 and 2 as their own unit
/// and returns at once.
async fn layer2(rt: &Runtime, bot: &str, json: bool) -> anyhow::Result<()> {
    let unit = memory_ops::test_run_layer2(
        &rt.repo,
        bot,
        &kronloop_scheduler::RealCommandRunner,
        kronloop_scheduler::DriverKind::current(),
        &rt.runner_path,
        false,
        &audit(rt),
    )
    .await?;
    if json {
        return print_json(&serde_json::json!({ "unit": unit, "layer": 2 }));
    }
    println!(
        "memory test with the model started as {unit}; it uses 1 or 2 of today's upkeep runs. See the result with `kronloopctl memory test history --bot {bot}`"
    );
    Ok(())
}

async fn import(rt: &Runtime, a: TestImport, json: bool) -> anyhow::Result<()> {
    let lines = memory_ops::test_import(
        &rt.repo,
        &rt.dirs,
        &a.bot,
        &a.file,
        a.dry_run,
        kronloop_core::env_mode::in_run(),
        &audit(rt),
    )
    .await?;
    let rejected = lines.iter().filter(|l| l.result.is_err()).count();
    if json {
        print_json(&memory_ops::import_json(&lines))?;
    } else {
        for v in memory_ops::import_json(&lines)
            .as_array()
            .into_iter()
            .flatten()
        {
            let block = v["block"].as_str().unwrap_or("");
            let block = if block.is_empty() { "-" } else { block };
            let what = match v["result"].as_str().unwrap_or("") {
                "new" if a.dry_run => "would import".to_string(),
                "new" => "imported".to_string(),
                "already_there" => "already there".to_string(),
                "skipped" => "skipped (keep: no)".to_string(),
                _ => format!("rejected: {}", v["reason"].as_str().unwrap_or("")),
            };
            println!("{block}\tline {}\t{what}", v["line"]);
        }
        if a.dry_run {
            println!("dry run: nothing was written");
        }
    }
    if rejected > 0 {
        return Err(UsageError::new(format!(
            "{rejected} block(s) rejected; fix them and import again (imported blocks stay)"
        ))
        .into());
    }
    Ok(())
}

/// The draft's cap (spec §7.8: the answering runs' 300 s).
const T_DRAFT: u64 = 300;
/// At most this much of the model's question file is read.
const MAX_DRAFT_BYTES: u64 = 256 * 1024;

fn draft_prompt(count: u32) -> String {
    format!(
        "This is the memory test draft. Read the memory files in the folder `memory/` here. \
Write about {count} test questions about what they say to the file QUESTIONS.md in this folder, \
in exactly this format, one block per question:\n\n\
## Q1\n\
category: single_fact        # single_fact | multi_source | temporal | update | abstention\n\
lang: en                     # en | nl\n\
question: <the question>\n\
answer: <the expected answer>\n\
must_contain: <terms; separated by ;>\n\
sources: <ids from the files' frontmatter that hold the answer; empty for abstention>\n\
keep: yes\n\n\
Number the blocks Q1, Q2, … Change nothing else."
    )
}

/// An executable named `program` on PATH.
fn find_program(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(program))
        .find(|p| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(p)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                p.is_file()
            }
        })
}

/// Copies the bot's active and dormant knowledge files (and `index.md`)
/// into `work/memory/`: the draft run reads the copy, never the memory
/// folder itself.
async fn copy_memory(rt: &Runtime, bot_id: &str, work: &Path) -> anyhow::Result<()> {
    let memory = rt.dirs.kronbot_memory_dir(bot_id);
    let mut rels: Vec<String> = rt
        .repo
        .list_entities(bot_id, None, false)
        .await?
        .into_iter()
        .map(|e| e.path)
        .collect();
    rels.push("index.md".into());
    for rel in rels {
        let src = memory.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_DRAFT_BYTES {
            continue;
        }
        let dest = work.join("memory").join(&rel);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(&src, &dest)?;
    }
    Ok(())
}

fn read_capped(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_DRAFT_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// `memory test draft`: one upkeep invocation (kind `draft`, budget
/// reserved first) on the bot's runtime. The model works on a copy of the
/// memory files in a work folder; its question blocks are written to
/// `<data dir>/owner/test-drafts/<slug>-<date>.md`, outside the memory
/// folder, for the owner to edit and import.
async fn draft(rt: &Runtime, a: TestDraft, json: bool) -> anyhow::Result<()> {
    owner_only("drafting test questions")?;
    let bot = memory_ops::layout2_bot(&rt.repo, &a.bot).await?;
    let drafts = rt.dirs.owner_dir().join("test-drafts");
    let work = drafts.join(format!(".work-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work)?;
    let result = draft_in(rt, &bot, a.count, &work, &drafts).await;
    let _ = std::fs::remove_dir_all(&work);
    let (path, blocks) = result?;
    if json {
        return print_json(&serde_json::json!({ "path": path, "blocks": blocks }));
    }
    println!(
        "{blocks} question blocks drafted to {}; edit it, then `kronloopctl memory test import --bot {} {} --dry-run`",
        path.display(),
        bot.slug,
        path.display()
    );
    Ok(())
}

async fn draft_in(
    rt: &Runtime,
    bot: &kronloop_core::kronbot::Kronbot,
    count: u32,
    work: &Path,
    drafts: &Path,
) -> anyhow::Result<(PathBuf, usize)> {
    memory_ops::refuse_unsupported_runtime(bot)?;
    copy_memory(rt, &bot.id, work).await?;
    rt.repo
        .record_upkeep_invocation(&bot.id, None, "draft", T_DRAFT as i64)
        .await
        .map_err(|e| {
            memory_ops::invalid(
                "budget",
                format!("no draft: the upkeep budget refused it ({e})"),
            )
        })?;
    let (_, pin) = memory_ops::claude_config(&rt.repo).await?;
    let settings = rt.repo.sleep_settings(&bot.id).await?;
    let model = settings
        .consolidation_model
        .clone()
        .or_else(|| bot.default_model.clone());
    let invocation = build_upkeep_invocation_with(UpkeepInput {
        bot,
        kind: UpkeepKind::Draft,
        cwd: work,
        read_dir: work,
        prompt: draft_prompt(count),
        model: model.as_deref(),
        pin_settings: pin != "off",
        context: None,
        block_via_file: true,
    });
    let program = find_program(invocation.program).ok_or_else(|| {
        memory_ops::invalid(
            "runtime",
            format!("`{}` was not found on PATH", invocation.program),
        )
    })?;
    let host = std::env::vars().collect();
    let env = kronloop_core::env_mode::child_env(
        EnvMode::Clean,
        &host,
        &invocation.spec,
        invocation.model.as_deref(),
        None,
    );
    let outcome = kronloop_run::spawn::spawn_and_stream(kronloop_run::spawn::SpawnSpec {
        program,
        args: invocation.args,
        cwd: invocation.cwd.as_ref().map(PathBuf::from),
        env,
        log_path: work.join("draft.log"),
        timeout: kronloop_run::consolidate::scaled(Duration::from_secs(T_DRAFT)),
        manage_process_group: false,
        clear_env: true,
        stdin: invocation.stdin,
        on_spawn: None,
    })
    .await?;
    if outcome.timed_out || outcome.exit_code != 0 {
        anyhow::bail!(
            "the draft run {}; nothing was written",
            if outcome.timed_out {
                "timed out".to_string()
            } else {
                format!("exited {}", outcome.exit_code)
            }
        );
    }
    let text = read_capped(&work.join("QUESTIONS.md")).unwrap_or_default();
    let blocks = parse_question_file(&text)
        .iter()
        .filter(|b| b.is_ok())
        .count();
    if blocks == 0 {
        anyhow::bail!("the draft run wrote no question blocks; nothing was written");
    }
    let day = memory_ops::local_today();
    let path = memory_ops::free_name(drafts, &format!("{}-{day}", bot.slug));
    std::fs::write(&path, text)?;
    Ok((path, blocks))
}
