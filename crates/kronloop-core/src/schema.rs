use crate::cron;
use crate::errors::{CoreError, CoreResult};
use crate::job::{Job, JobPatch, NewJob};

fn err(field: &str, msg: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: msg.into(),
    }
}

fn valid_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn check_name(name: &str) -> CoreResult<()> {
    if name.trim().is_empty() {
        return Err(err("name", "cannot be empty"));
    }
    if name.len() > 64 {
        return Err(err("name", "max 64 characters"));
    }
    if !name.chars().all(valid_name_char) {
        return Err(err("name", "only letters, digits, `-`, `_`"));
    }
    Ok(())
}

fn check_prompt_body(s: &str) -> CoreResult<()> {
    if s.trim().is_empty() {
        return Err(err("prompt_body", "cannot be empty"));
    }
    Ok(())
}

fn check_timeout_sec(t: i64) -> CoreResult<()> {
    if !(1..=86_400).contains(&t) {
        return Err(err("timeout_sec", "must be between 1 and 86400"));
    }
    Ok(())
}

fn check_allowed_tools(tools: &[String]) -> CoreResult<()> {
    for t in tools {
        if t.trim().is_empty() {
            return Err(err("allowed_tools", "entries cannot be blank"));
        }
    }
    Ok(())
}

/// "Full access, ask first" runs Claude Code with full access behind the
/// Kronloop hook: it cannot be combined with skipping all checks, and only
/// Claude Code has the hook.
pub fn check_ask_first(
    ask_first: bool,
    dangerously_skip_permissions: bool,
    runtime: crate::runtime::RuntimeKind,
) -> CoreResult<()> {
    if !ask_first {
        return Ok(());
    }
    if dangerously_skip_permissions {
        return Err(err(
            "ask_first",
            "Full access, ask first can't be combined with Skip all checks.",
        ));
    }
    if runtime != crate::runtime::RuntimeKind::Claude {
        return Err(err(
            "ask_first",
            "Full access, ask first needs Claude Code.",
        ));
    }
    Ok(())
}

/// "Boxed, ask first" puts Claude Code in its own sandbox behind the
/// ask-first hook: it needs ask first, Claude Code, and Linux or macOS
/// (Boxed spec §7: Windows comes later).
pub fn check_boxed(
    boxed: bool,
    ask_first: bool,
    runtime: crate::runtime::RuntimeKind,
) -> CoreResult<()> {
    if !boxed {
        return Ok(());
    }
    if cfg!(windows) {
        return Err(err("boxed", "Boxed needs Linux or macOS."));
    }
    if runtime != crate::runtime::RuntimeKind::Claude {
        return Err(err("boxed", "Boxed needs Claude Code."));
    }
    if !ask_first {
        return Err(err("boxed", "Boxed needs ask first."));
    }
    Ok(())
}

/// The home-relative never-readable paths. A box folder may not be one of
/// them, lie inside one, or hold one.
// keep in sync with ask::boxing::NEVER_READABLE
const NEVER_READABLE_IN_HOME: &[&str] = &[
    ".claude",
    ".ssh",
    ".gnupg",
    ".aws",
    ".config/gh",
    ".netrc",
    ".docker/config.json",
    ".kube",
    ".local/share/keyrings",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "Library/Keychains",
    ".config/kronloop",
];

/// `a` is `b`, inside `b`, or holds `b`.
fn overlaps(a: &std::path::Path, b: &std::path::Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// `p` and, when it exists, the real path behind it.
fn both_forms(p: &std::path::Path) -> [std::path::PathBuf; 2] {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    [p.to_path_buf(), real]
}

/// A boxed job's working folder follows the `box_folders` rules (field
/// `cwd`), except that a folder inside the job's own bot folder (`bot_dir`,
/// compared by real paths) is allowed, unless it is under that folder's
/// `memory-snapshots/`. A Kronbot job may leave it unset: its bot's folder
/// is used. `bot_dir` is `None` for a plain job.
pub fn check_boxed_cwd(
    cwd: Option<&str>,
    bot_dir: Option<&std::path::Path>,
    data_dir: &std::path::Path,
    home: &std::path::Path,
) -> CoreResult<()> {
    let Some(cwd) = cwd else {
        return match bot_dir {
            Some(_) => Ok(()),
            None => Err(err("cwd", "A boxed job needs a working folder.")),
        };
    };
    let path = std::path::Path::new(cwd);
    if let (true, Some(bot), Ok(real)) = (
        path.is_absolute(),
        bot_dir.and_then(|b| std::fs::canonicalize(b).ok()),
        std::fs::canonicalize(path),
    ) {
        if real.is_dir()
            && real.starts_with(&bot)
            && !real.starts_with(bot.join("memory-snapshots"))
        {
            return Ok(());
        }
    }
    check_box_folders(&[cwd.to_string()], data_dir, home).map_err(|e| match e {
        CoreError::Validation { message, .. } => err("cwd", message),
        other => other,
    })
}

/// The folders a boxed job may change besides its working folder: each one
/// absolute, existing and a directory (compared by its real path, so a
/// symlink can't point around the rules), and never `/`, the home folder or
/// a folder holding it, Kronloop's data folder (or a folder inside or around
/// it), `~/.claude` or another never-readable path.
pub fn check_box_folders(
    folders: &[String],
    data_dir: &std::path::Path,
    home: &std::path::Path,
) -> CoreResult<()> {
    let homes = both_forms(home);
    let datas = both_forms(data_dir);
    for folder in folders {
        let refuse = |why: &str| Err(err("box_folders", format!("{folder}: {why}")));
        if folder.trim().is_empty() {
            return Err(err("box_folders", "A folder can't be blank."));
        }
        let path = std::path::Path::new(folder);
        if !path.is_absolute() {
            return refuse("use the full path to the folder.");
        }
        let real = match std::fs::canonicalize(path) {
            Ok(real) => real,
            Err(_) => return refuse("that folder doesn't exist."),
        };
        if !real.is_dir() {
            return refuse("that is a file, not a folder.");
        }
        if real.parent().is_none() {
            return refuse("the whole disk can't be a bot's folder.");
        }
        if homes.iter().any(|h| h.starts_with(&real)) {
            return refuse("your home folder can't be a bot's folder.");
        }
        if datas.iter().any(|d| overlaps(&real, d)) {
            return refuse("Kronloop's data folder is off limits to bots.");
        }
        for rel in NEVER_READABLE_IN_HOME {
            let hit = homes
                .iter()
                .flat_map(|h| both_forms(&h.join(rel)))
                .any(|n| overlaps(&real, &n));
            if hit {
                return refuse(&format!("~/{rel} is off limits to bots."));
            }
        }
    }
    Ok(())
}

pub fn validate_new(nj: &NewJob) -> CoreResult<()> {
    if let Some(runtime) = &nj.runtime {
        crate::runtime::validate_runtime(runtime)?;
    }
    if let Some(model) = &nj.model {
        crate::runtime::validate_model("model", model)?;
    }
    check_name(&nj.name)?;
    check_prompt_body(&nj.prompt_body)?;
    cron::validate_expression(&nj.cron).map_err(|e| err("cron", e.to_string()))?;
    if let Some(t) = nj.timeout_sec {
        check_timeout_sec(t)?;
    }
    if let Some(ref tools) = nj.allowed_tools {
        check_allowed_tools(tools)?;
    }
    Ok(())
}

pub fn validate_patch(patch: &JobPatch, current: &Job) -> CoreResult<()> {
    if matches!(
        current.kind,
        crate::job::JobKind::Consolidation | crate::job::JobKind::DueCheck
    ) {
        return Err(err("kind", "system jobs cannot be edited"));
    }
    if let Some(Some(runtime)) = &patch.runtime {
        crate::runtime::validate_runtime(runtime)?;
    }
    if let Some(Some(model)) = &patch.model {
        crate::runtime::validate_model("model", model)?;
    }
    if let Some(ref name) = patch.name {
        if name != &current.name {
            check_name(name)?;
        }
    }
    if let Some(ref cron) = patch.cron {
        cron::validate_expression(cron).map_err(|e| err("cron", e.to_string()))?;
    }
    if let Some(ref body) = patch.prompt_body {
        check_prompt_body(body)?;
    }
    if let Some(t) = patch.timeout_sec {
        check_timeout_sec(t)?;
    }
    if let Some(Some(ref tools)) = patch.allowed_tools {
        check_allowed_tools(tools)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(res: CoreResult<()>) -> String {
        match res {
            Err(CoreError::Validation { field, message }) if field == "box_folders" => message,
            other => panic!("expected a box_folders refusal, got {other:?}"),
        }
    }

    #[test]
    fn box_folders_rejects() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = home.join(".local/share/kronloop");
        for d in [
            data.join("kronbots/b1"),
            home.join(".ssh/x"),
            home.join(".claude/projects"),
            home.join("projects/site"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join("notes.txt"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("projects/keys")).unwrap();

        let s = |p: &std::path::Path| p.to_string_lossy().to_string();
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut cases: Vec<(String, &str)> = vec![
            (String::new(), "can't be blank"),
            ("rel/dir".into(), "full path"),
            ("/".into(), "whole disk"),
            (s(&home), "home folder"),
            (s(tmp.path()), "home folder"),
            (s(&data), "data folder"),
            (s(&data.join("kronbots/b1")), "data folder"),
            (s(&home.join(".local")), "data folder"),
            (s(&home.join(".ssh/x")), "~/.ssh is off limits"),
            (s(&home.join(".claude/projects")), "~/.claude is off limits"),
            (s(&home.join("missing")), "doesn't exist"),
            (s(&home.join("notes.txt")), "not a folder"),
        ];
        #[cfg(unix)]
        cases.push((s(&home.join("projects/keys")), "~/.ssh is off limits"));
        for (case, why) in &cases {
            let msg = refusal(check_box_folders(std::slice::from_ref(case), &data, &home));
            assert!(msg.contains(case.as_str()), "{case}: {msg}");
            assert!(msg.contains(why), "{case}: {msg}");
        }
        // One bad folder in a list refuses the list.
        refusal(check_box_folders(
            &[s(&home.join("projects/site")), "rel/dir".into()],
            &data,
            &home,
        ));
        // An existing absolute folder passes, and so does an empty list.
        check_box_folders(&[s(&home.join("projects/site"))], &data, &home).unwrap();
        check_box_folders(&[], &data, &home).unwrap();
    }
}
