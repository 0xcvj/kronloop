//! The box of a boxed Kronbot job (spec `2026-11-28-kronbot-boxed-design.md`
//! §4): which folders it may write, what it may never read, the `sandbox`
//! block of Claude Code's `--settings`, and the hook's checks for what the
//! sandbox does not cover (Claude's file tools and the
//! `dangerouslyDisableSandbox` escape, spec §8).
//!
//! Pure: no database, no processes. The only file system access is
//! `canonicalize`, so symlinks are followed before paths are compared.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use super::matcher::ToolCall;

/// Paths a boxed job may never read, from the box or through a file tool
/// (spec §4.3). A `~/` prefix means the owner's home folder. Kronloop's data
/// folder (minus the bot's own folder) is added by `box_config`.
pub const NEVER_READABLE: &[&str] = &[
    "~/.claude",
    "~/.ssh",
    "~/.gnupg",
    "~/.aws",
    "~/.config/gh",
    "~/.netrc",
    "~/.docker/config.json",
    "~/.kube",
    "~/.local/share/keyrings",
    "~/.mozilla",
    "~/.config/google-chrome",
    "~/.config/chromium",
    "~/Library/Application Support/Google/Chrome",
    "~/Library/Application Support/Firefox",
    "~/Library/Keychains",
    "~/.config/kronloop",
];

/// The folder under the bot's own folder that holds Kronloop's memory
/// snapshots: inside the bot's folder, but not the bot's to write.
const MEMORY_SNAPSHOTS: &str = "memory-snapshots";

/// Paths at the top of each write root (temp folders excepted) that the
/// shell may not write when they exist as the box is built (`denyWrite`):
/// they make code run later as the owner (git hooks, config and gitdir
/// redirects, Claude's and editors' project settings, MCP servers, direnv).
/// Not all of `.git`, or `git commit` in the box breaks.
///
/// Known limits, for the shell only (file tools ask, see
/// `PROTECTED_DIR_NAMES`): nested repos, anything on this list made during
/// the run (`git init`), and a `.git` *file* (gitdir redirect) made during
/// the run are not covered.
pub const PROTECTED_IN_ROOTS: &[&str] = &[
    ".git/hooks",
    ".git/config",
    ".git/commondir",
    ".git/info",
    ".git/modules",
    ".claude",
    ".mcp.json",
    ".envrc",
    ".vscode",
];

/// A file-tool write with one of these as a path component below its write
/// root (any depth, so nested repos too) asks like a write outside the
/// folders. Compared case-insensitively on every platform.
const PROTECTED_DIR_NAMES: &[&str] = &[".git", ".claude", ".vscode"];

/// The same for these file names, at any depth.
const PROTECTED_FILE_NAMES: &[&str] = &[".mcp.json", ".envrc"];

/// One boxed run's box. All paths are canonical (symlinks followed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxConfig {
    /// The job's working folder (first), the bot's folder, the job's
    /// folders, then the temp folders.
    pub write_roots: Vec<PathBuf>,
    /// Kronloop's data folder, then `NEVER_READABLE` with `~` expanded.
    pub deny_read: Vec<PathBuf>,
    /// The bot's own folder inside the data folder: readable, writable
    /// except its `memory-snapshots/`.
    pub read_exceptions: Vec<PathBuf>,
    /// The home folder `~` stands for in tool paths.
    pub home: PathBuf,
    /// The temp folders (also in `write_roots`). Claude's sandbox lets
    /// commands write there anyway, so `sandbox_settings` leaves them out.
    pub tmp_roots: Vec<PathBuf>,
    /// Paths the shell may not write though they are inside a write root:
    /// the bot's `memory-snapshots/`, then the `PROTECTED_IN_ROOTS` that
    /// exist when the box is built (see its known limits; file tools still
    /// ask, `check_box`).
    pub deny_write: Vec<PathBuf>,
}

/// The box of a run: `cwd` is the job's working folder, `bot_dir` the bot's
/// `kronbots/<id>/`, `folders` the job's `box_folders`, `tmp` the temp
/// folders (`/tmp` and `$TMPDIR`). Nothing here reads the environment.
pub fn box_config(
    home: &Path,
    data_dir: &Path,
    bot_dir: &Path,
    cwd: &Path,
    folders: &[PathBuf],
    tmp: &[PathBuf],
) -> BoxConfig {
    let root = |p: &Path| real(&lexical(&expand_home(p, home)));
    let bot = root(bot_dir);
    let tmp_roots: Vec<PathBuf> = tmp.iter().map(|p| root(p)).collect();
    let mut write_roots = vec![root(cwd), bot.clone()];
    write_roots.extend(folders.iter().map(|p| root(p)));
    write_roots.extend(tmp_roots.iter().cloned());
    let write_roots = dedup(write_roots);
    let mut deny_read = vec![root(data_dir)];
    deny_read.extend(NEVER_READABLE.iter().map(|p| root(Path::new(p))));
    let mut deny_write = vec![bot.join(MEMORY_SNAPSHOTS)];
    deny_write.extend(existing_protected(&write_roots, &tmp_roots));
    BoxConfig {
        write_roots,
        deny_read,
        read_exceptions: vec![bot],
        home: home.to_path_buf(),
        tmp_roots,
        deny_write,
    }
}

/// Every `PROTECTED_IN_ROOTS` path of the write roots that are not temp
/// folders, by root, in list order.
fn protected(write_roots: &[PathBuf], tmp_roots: &[PathBuf]) -> Vec<PathBuf> {
    write_roots
        .iter()
        .filter(|r| !tmp_roots.contains(r))
        .flat_map(|r| PROTECTED_IN_ROOTS.iter().map(move |name| r.join(name)))
        .collect()
}

/// The protected paths that exist now (the sandbox's `denyWrite` takes only
/// those, so a missing `.git` can still be made by `git init`).
fn existing_protected(write_roots: &[PathBuf], tmp_roots: &[PathBuf]) -> Vec<PathBuf> {
    protected(write_roots, tmp_roots)
        .into_iter()
        .filter(|p| p.symlink_metadata().is_ok())
        .collect()
}

/// The `sandbox` object of the ask-first `--settings` JSON (Claude Code
/// 2.1.332 keys). No `network` key: the network stays open (spec B5).
pub fn sandbox_settings(cfg: &BoxConfig) -> serde_json::Value {
    let list = |paths: &mut dyn Iterator<Item = &PathBuf>| -> Vec<String> {
        paths.map(|p| p.to_string_lossy().into_owned()).collect()
    };
    serde_json::json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": true,
        "allowUnsandboxedCommands": true,
        "filesystem": {
            "allowWrite": list(&mut cfg.write_roots.iter().filter(|p| !cfg.tmp_roots.contains(p))),
            "denyRead": list(&mut cfg.deny_read.iter()),
            "allowRead": list(&mut cfg.read_exceptions.iter()),
            "denyWrite": list(&mut cfg.deny_write.iter()),
        }
    })
}

/// What the hook does with a tool call of a boxed job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxVerdict {
    /// Not the box's business: the ask-first matcher decides next.
    Inside,
    /// A file tool writes outside the folders: ask (rule `outside_folders`).
    AskOutsideFolders { path: String },
    /// A file tool writes to a protected name inside the folders: ask
    /// (rule `protected_name`).
    AskProtectedName { path: String },
    /// A shell command wants to leave the box: ask (rule `outside_box`).
    AskOutsideBox { command: String },
    /// A never-readable path, read or written: refuse at once.
    OffLimits { path: String },
}

/// The box check for one tool call (spec §4.4), before the ask-first
/// matcher. Shell commands are the sandbox's job unless they ask to leave
/// it; file tools are checked here, with their paths resolved first.
pub fn check_box(call: &ToolCall, cfg: &BoxConfig) -> BoxVerdict {
    if call.tool == "Bash" {
        let escape = call.input.get("dangerouslyDisableSandbox") == Some(&serde_json::json!(true));
        if !escape {
            return BoxVerdict::Inside;
        }
        let command = call
            .input
            .get("command")
            .and_then(|c| c.as_str())
            .unwrap_or_default();
        return BoxVerdict::AskOutsideBox {
            command: command.to_string(),
        };
    }
    let Some(raw) = tool_path(call) else {
        return BoxVerdict::Inside;
    };
    // Claude reports the session's cwd; without one, the job's folder.
    let Some(cwd) = call
        .cwd
        .as_deref()
        .or(cfg.write_roots.first().map(PathBuf::as_path))
    else {
        return BoxVerdict::Inside;
    };
    let paths = resolved(Path::new(raw), cwd, &cfg.home);
    if let Some(p) = paths.iter().find(|p| off_limits(p, cfg)) {
        return BoxVerdict::OffLimits { path: shown(p) };
    }
    if matches!(call.tool.as_str(), "Glob" | "Grep" | "LS") {
        // Blunt and fail closed: a glob that could climb out of its search
        // root (`..` anywhere, or `{`/`[` before a `/`) is refused whole.
        // Known limit: Glob/Grep through a symlinked folder can at most
        // reveal file names (Read checks the real path; ripgrep doesn't
        // follow symlinks by default).
        let field = |k: &str| call.input.get(k).and_then(|v| v.as_str());
        let pattern = if call.tool == "Glob" {
            field("pattern")
        } else {
            None
        };
        let filter = if call.tool == "Grep" {
            field("glob")
        } else {
            None
        };
        if let Some(g) = [pattern, filter]
            .into_iter()
            .flatten()
            .find(|g| risky_glob(g))
        {
            return BoxVerdict::OffLimits {
                path: g.to_string(),
            };
        }
        // A search root above a forbidden folder would walk into it; a
        // Glob pattern's fixed folder part is a search root too (absolute,
        // or joined to the search root).
        let mut roots = paths.clone();
        if let Some(prefix) = pattern.and_then(glob_prefix) {
            for root in &paths {
                roots.extend(resolved(Path::new(prefix), root, &cfg.home));
            }
        }
        if let Some(r) = roots
            .iter()
            .find(|r| off_limits(r, cfg) || covers_forbidden(r, cfg))
        {
            return BoxVerdict::OffLimits { path: shown(r) };
        }
    }
    if matches!(
        call.tool.as_str(),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit"
    ) {
        // Outside the folders wins over a protected name: a path the owner
        // would read as "inside" is only called so when every form of it is.
        let blocked: Vec<&PathBuf> = paths.iter().filter(|p| !writable(p, cfg)).collect();
        if let Some(p) = blocked.iter().find(|p| !in_folders(p, cfg)) {
            return BoxVerdict::AskOutsideFolders { path: shown(p) };
        }
        if let Some(p) = blocked.first() {
            return BoxVerdict::AskProtectedName { path: shown(p) };
        }
    }
    BoxVerdict::Inside
}

/// The path a tool call touches: `file_path`, `notebook_path` or `path`;
/// Glob, Grep and LS without a `path` search the cwd (`"."`).
fn tool_path(call: &ToolCall) -> Option<&str> {
    let field = |k: &str| call.input.get(k).and_then(|v| v.as_str());
    field("file_path")
        .or_else(|| field("notebook_path"))
        .or_else(|| field("path"))
        .filter(|p| !p.is_empty())
        .or_else(|| matches!(call.tool.as_str(), "Glob" | "Grep" | "LS").then_some("."))
}

fn off_limits(p: &Path, cfg: &BoxConfig) -> bool {
    cfg.deny_read.iter().any(|d| p.starts_with(d))
        && !cfg.read_exceptions.iter().any(|e| p.starts_with(e))
}

/// `root` is, or is above, a forbidden folder that is not the bot's own.
fn covers_forbidden(root: &Path, cfg: &BoxConfig) -> bool {
    cfg.deny_read
        .iter()
        .any(|d| d.starts_with(root) && !cfg.read_exceptions.iter().any(|e| d.starts_with(e)))
}

/// `..` anywhere, or a `{` or `[` with a `/` after it.
fn risky_glob(g: &str) -> bool {
    g.contains("..") || g.find(['{', '[']).is_some_and(|at| g[at..].contains('/'))
}

/// The fixed folder a Glob pattern starts in: the text before the first
/// `*`, `?`, `[` or `{`, cut back to the last `/`. Absolute (`/…`, `~/…`)
/// or relative to the search root; `None` without a `/`.
fn glob_prefix(pattern: &str) -> Option<&str> {
    let head = &pattern[..pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len())];
    match head.rfind('/')? {
        0 => Some("/"),
        cut => Some(&head[..cut]),
    }
}

fn writable(p: &Path, cfg: &BoxConfig) -> bool {
    in_folders(p, cfg) && !has_protected_name(p, cfg)
}

/// Below a write root and not in the bot's `memory-snapshots/`.
fn in_folders(p: &Path, cfg: &BoxConfig) -> bool {
    cfg.write_roots.iter().any(|r| p.starts_with(r))
        && !cfg
            .read_exceptions
            .iter()
            .any(|e| p.starts_with(e.join(MEMORY_SNAPSHOTS)))
}

/// `p` is, below a write root that is not a temp folder, inside a
/// `PROTECTED_DIR_NAMES` folder or a `PROTECTED_FILE_NAMES` file.
fn has_protected_name(p: &Path, cfg: &BoxConfig) -> bool {
    cfg.write_roots
        .iter()
        .filter(|r| !cfg.tmp_roots.contains(r))
        .filter_map(|r| p.strip_prefix(r).ok())
        .any(|rel| {
            let names: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
                .collect();
            names
                .iter()
                .any(|n| PROTECTED_DIR_NAMES.contains(&n.as_str()))
                || names
                    .last()
                    .is_some_and(|n| PROTECTED_FILE_NAMES.contains(&n.as_str()))
        })
}

fn shown(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The real paths `raw` may stand for: `..` taken by text before symlinks
/// (as a caller that normalizes the path first), and `..` taken after
/// symlinks (as the kernel walks it). The box checks both.
fn resolved(raw: &Path, cwd: &Path, home: &Path) -> Vec<PathBuf> {
    let expanded = expand_home(raw, home);
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    };
    let by_text = real(&lexical(&joined));
    let by_kernel = real(&joined);
    if by_text == by_kernel {
        vec![by_text]
    } else {
        vec![by_text, by_kernel]
    }
}

/// `~` and `~/…` with the given home; anything else as is.
fn expand_home(p: &Path, home: &Path) -> PathBuf {
    let mut parts = p.components();
    match parts.next() {
        Some(Component::Normal(first)) if first == "~" => home.join(parts.as_path()),
        _ => p.to_path_buf(),
    }
}

/// `.` dropped and `..` taken by text (no file system access).
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in p.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `p` with symlinks followed: the longest prefix that exists is
/// canonicalized (the kernel's walk, `..` after a symlink included), the
/// rest that does not exist yet is added by text.
pub(crate) fn real(p: &Path) -> PathBuf {
    let parts: Vec<Component> = p.components().collect();
    for n in (1..=parts.len()).rev() {
        let prefix: PathBuf = parts[..n].iter().collect();
        if let Ok(mut out) = std::fs::canonicalize(&prefix) {
            let rest: Vec<OsString> = parts[n..]
                .iter()
                .map(|c| c.as_os_str().to_os_string())
                .collect();
            for part in rest {
                match part.to_str() {
                    Some(".") => {}
                    Some("..") => {
                        out.pop();
                    }
                    _ => out.push(part),
                }
            }
            return out;
        }
    }
    lexical(p)
}

fn dedup(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for p in paths {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::matcher::{check, Rule, RuleKey};
    use crate::ask::store::StoredRule;
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    struct Fx {
        _dir: TempDir,
        root: PathBuf,
        home: PathBuf,
        data: PathBuf,
        bot: PathBuf,
        work: PathBuf,
        extra: PathBuf,
        tmp: PathBuf,
        cfg: BoxConfig,
    }

    /// root/{home/{.ssh,.local/share/kronloop/{kronloop.db,kronbots/{b1,b2}},proj},extra,tmp,outside}
    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let data = home.join(".local/share/kronloop");
        let bot = data.join("kronbots/b1");
        let work = home.join("proj");
        let extra = root.join("extra");
        let tmp = root.join("tmp");
        for d in [
            home.join(".ssh"),
            bot.join(MEMORY_SNAPSHOTS),
            data.join("kronbots/b2"),
            work.clone(),
            extra.clone(),
            tmp.clone(),
            root.join("outside"),
        ] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(home.join(".ssh/id_rsa"), "key").unwrap();
        fs::write(data.join("kronloop.db"), "db").unwrap();
        let cfg = box_config(
            &home,
            &data,
            &bot,
            &work,
            std::slice::from_ref(&extra),
            std::slice::from_ref(&tmp),
        );
        Fx {
            _dir: dir,
            root,
            home,
            data,
            bot,
            work,
            extra,
            tmp,
            cfg,
        }
    }

    fn call(tool: &str, input: serde_json::Value, cwd: &Path) -> ToolCall {
        ToolCall {
            tool: tool.into(),
            input,
            cwd: Some(cwd.to_path_buf()),
        }
    }

    fn write(f: &Fx, path: impl AsRef<Path>) -> BoxVerdict {
        let p = path.as_ref().to_string_lossy().to_string();
        check_box(
            &call("Write", json!({ "file_path": p, "content": "x" }), &f.work),
            &f.cfg,
        )
    }

    fn read(f: &Fx, path: impl AsRef<Path>) -> BoxVerdict {
        let p = path.as_ref().to_string_lossy().to_string();
        check_box(&call("Read", json!({ "file_path": p }), &f.work), &f.cfg)
    }

    fn ask(p: &Path) -> BoxVerdict {
        BoxVerdict::AskOutsideFolders {
            path: p.to_string_lossy().to_string(),
        }
    }

    fn guarded(p: &Path) -> BoxVerdict {
        BoxVerdict::AskProtectedName {
            path: p.to_string_lossy().to_string(),
        }
    }

    fn off(p: &Path) -> BoxVerdict {
        BoxVerdict::OffLimits {
            path: p.to_string_lossy().to_string(),
        }
    }

    #[cfg(unix)]
    fn symlink(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[test]
    fn never_readable_list_and_deny_read() {
        assert_eq!(NEVER_READABLE.len(), 16);
        assert!(NEVER_READABLE.contains(&"~/.ssh"));
        assert!(NEVER_READABLE.contains(&"~/.config/kronloop"));
        let f = fx();
        assert_eq!(f.cfg.deny_read[0], f.data);
        assert_eq!(f.cfg.deny_read.len(), 1 + NEVER_READABLE.len());
        assert!(f.cfg.deny_read.contains(&f.home.join(".ssh")));
        assert!(f
            .cfg
            .deny_read
            .contains(&f.home.join(".docker/config.json")));
        assert_eq!(f.cfg.read_exceptions, vec![f.bot.clone()]);
        assert_eq!(
            f.cfg.write_roots,
            vec![
                f.work.clone(),
                f.bot.clone(),
                f.extra.clone(),
                f.tmp.clone()
            ]
        );
        assert_eq!(f.cfg.tmp_roots, vec![f.tmp.clone()]);
        assert_eq!(f.cfg.home, f.home);
    }

    #[test]
    fn write_inside_work_folder_is_inside() {
        let f = fx();
        assert_eq!(write(&f, f.work.join("a.txt")), BoxVerdict::Inside);
        assert_eq!(write(&f, "src/new/x.rs"), BoxVerdict::Inside);
        assert_eq!(write(&f, "~/proj/b.txt"), BoxVerdict::Inside);
        let edit = call(
            "Edit",
            json!({ "file_path": f.work.join("a.txt"), "old_string": "a", "new_string": "b" }),
            &f.work,
        );
        assert_eq!(check_box(&edit, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn write_outside_asks() {
        let f = fx();
        assert_eq!(write(&f, "~/notes.md"), ask(&f.home.join("notes.md")));
        assert_eq!(
            write(&f, f.root.join("outside/x")),
            ask(&f.root.join("outside/x"))
        );
        for tool in ["Edit", "MultiEdit"] {
            let c = call(tool, json!({ "file_path": "~/notes.md" }), &f.work);
            assert_eq!(check_box(&c, &f.cfg), ask(&f.home.join("notes.md")));
        }
        let nb = call(
            "NotebookEdit",
            json!({ "notebook_path": f.root.join("outside/n.ipynb"), "new_source": "x" }),
            &f.work,
        );
        assert_eq!(check_box(&nb, &f.cfg), ask(&f.root.join("outside/n.ipynb")));
        // A sibling whose name starts like the work folder is outside.
        assert_eq!(
            write(&f, f.home.join("proj-other/x")),
            ask(&f.home.join("proj-other/x"))
        );
    }

    #[test]
    fn write_to_extra_folder_is_inside() {
        let f = fx();
        assert_eq!(write(&f, f.extra.join("deep/new.md")), BoxVerdict::Inside);
    }

    #[test]
    fn write_to_tmp_is_inside() {
        let f = fx();
        assert_eq!(write(&f, f.tmp.join("scratch.txt")), BoxVerdict::Inside);
    }

    #[test]
    fn write_into_memory_snapshots_asks() {
        let f = fx();
        let snap = f.bot.join("memory-snapshots/2026-11-28.md");
        assert_eq!(write(&f, &snap), ask(&snap));
        assert_eq!(write(&f, f.bot.join("notes.md")), BoxVerdict::Inside);
        // Reading them is fine: they are the bot's own.
        assert_eq!(read(&f, &snap), BoxVerdict::Inside);
    }

    #[test]
    fn relative_dotdot_escape_asks() {
        let f = fx();
        assert_eq!(write(&f, "../../x"), ask(&f.root.join("x")));
        assert_eq!(
            write(&f, f.work.join("a/../../notes.md")),
            ask(&f.home.join("notes.md"))
        );
        assert_eq!(read(&f, "../.ssh/id_rsa"), off(&f.home.join(".ssh/id_rsa")));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_out_of_work_folder_is_resolved() {
        let f = fx();
        symlink(&f.root.join("outside"), &f.work.join("out"));
        symlink(&f.home.join(".ssh"), &f.work.join("keys"));
        symlink(&f.data.join("kronbots/b2"), &f.work.join("other"));
        assert_eq!(
            write(&f, f.work.join("out/new.txt")),
            ask(&f.root.join("outside/new.txt"))
        );
        assert_eq!(read(&f, "keys/id_rsa"), off(&f.home.join(".ssh/id_rsa")));
        assert_eq!(
            write(&f, f.work.join("keys/new")),
            off(&f.home.join(".ssh/new"))
        );
        // `..` after a symlink: the kernel climbs from the link's target.
        assert_eq!(
            read(&f, "other/../../kronloop.db"),
            off(&f.data.join("kronloop.db"))
        );
        // A symlinked file, not only folders.
        symlink(&f.home.join(".ssh/id_rsa"), &f.work.join("k.txt"));
        assert_eq!(read(&f, "k.txt"), off(&f.home.join(".ssh/id_rsa")));
    }

    #[test]
    fn read_ssh_is_off_limits() {
        let f = fx();
        assert_eq!(read(&f, "~/.ssh/id_rsa"), off(&f.home.join(".ssh/id_rsa")));
        assert_eq!(read(&f, f.home.join(".ssh")), off(&f.home.join(".ssh")));
        let glob = call("Glob", json!({ "pattern": "*", "path": "~/.ssh" }), &f.work);
        assert_eq!(check_box(&glob, &f.cfg), off(&f.home.join(".ssh")));
        let ls = call("LS", json!({ "path": f.home.join(".ssh/") }), &f.work);
        assert_eq!(check_box(&ls, &f.cfg), off(&f.home.join(".ssh")));
        // Reading elsewhere is not the box's business.
        assert_eq!(read(&f, "/etc/hostname"), BoxVerdict::Inside);
        assert_eq!(read(&f, "~/notes.md"), BoxVerdict::Inside);
    }

    #[test]
    fn read_kronloop_db_is_off_limits() {
        let f = fx();
        assert_eq!(
            read(&f, f.data.join("kronloop.db")),
            off(&f.data.join("kronloop.db"))
        );
        assert_eq!(read(&f, &f.data), off(&f.data));
        assert_eq!(
            write(&f, f.data.join("kronloop.db")),
            off(&f.data.join("kronloop.db"))
        );
    }

    #[test]
    fn read_own_bot_folder_is_allowed() {
        let f = fx();
        assert_eq!(read(&f, f.bot.join("memory.md")), BoxVerdict::Inside);
        let grep = call("Grep", json!({ "pattern": "x", "path": f.bot }), &f.work);
        assert_eq!(check_box(&grep, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn read_other_bot_folder_is_off_limits() {
        let f = fx();
        let other = f.data.join("kronbots/b2");
        assert_eq!(
            read(&f, other.join("memory.md")),
            off(&other.join("memory.md"))
        );
        let grep = call("Grep", json!({ "pattern": "x", "path": other }), &f.work);
        assert_eq!(check_box(&grep, &f.cfg), off(&other));
        // A name that only starts like the bot's folder is another bot.
        let b10 = f.data.join("kronbots/b10/m.md");
        assert_eq!(read(&f, &b10), off(&b10));
    }

    #[test]
    fn grep_without_path_uses_cwd() {
        let f = fx();
        let ssh = f.home.join(".ssh");
        for tool in ["Grep", "Glob", "LS"] {
            let c = call(tool, json!({ "pattern": "PRIVATE" }), &ssh);
            assert_eq!(check_box(&c, &f.cfg), off(&ssh), "{tool}");
            let c = call(tool, json!({ "pattern": "PRIVATE" }), &f.work);
            assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside, "{tool}");
        }
        // A relative path joins the cwd.
        let c = call("Grep", json!({ "pattern": "x", "path": ".ssh" }), &f.home);
        assert_eq!(check_box(&c, &f.cfg), off(&ssh));
    }

    #[test]
    fn grep_over_home_is_off_limits() {
        let f = fx();
        for path in ["~", "~/", "/"] {
            let c = call(
                "Grep",
                json!({ "pattern": "PRIVATE", "path": path }),
                &f.work,
            );
            let want = if path == "/" {
                Path::new("/").to_path_buf()
            } else {
                f.home.clone()
            };
            assert_eq!(check_box(&c, &f.cfg), off(&want), "{path}");
        }
        // Over `.local/share`: the data folder is below it.
        let share = f.home.join(".local/share");
        let c = call("Grep", json!({ "pattern": "x", "path": share }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&share));
        // A cwd of home and no path is the same search.
        let c = call("Grep", json!({ "pattern": "x" }), &f.home);
        assert_eq!(check_box(&c, &f.cfg), off(&f.home));
    }

    #[test]
    fn glob_absolute_pattern_into_ssh_is_off_limits() {
        let f = fx();
        let ssh = f.home.join(".ssh");
        let pat = format!("{}/*", ssh.display());
        let c = call("Glob", json!({ "pattern": pat }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&ssh));
        let pat = format!("{}/id_r?a", ssh.display());
        let c = call("Glob", json!({ "pattern": pat, "path": f.work }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&ssh));
        // Above a forbidden folder: `<home>/**/id_rsa` searches all of home.
        let pat = format!("{}/**/id_rsa", f.home.display());
        let c = call("Glob", json!({ "pattern": pat }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&f.home));
        let c = call("Glob", json!({ "pattern": "~/.ssh/{a,b}" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&ssh));
        // Relative and harmless absolute patterns are not refused.
        let c = call("Glob", json!({ "pattern": "**/*.rs" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
        let pat = format!("{}/src/*.rs", f.work.display());
        let c = call("Glob", json!({ "pattern": pat }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn glob_relative_dotdot_is_off_limits() {
        let f = fx();
        for pat in ["../../.ssh/*", "src/../../x/*", "**/..", "a/../b"] {
            let c = call("Glob", json!({ "pattern": pat }), &f.work);
            assert_eq!(
                check_box(&c, &f.cfg),
                BoxVerdict::OffLimits { path: pat.into() },
                "{pat}"
            );
        }
        let c = call(
            "Grep",
            json!({ "pattern": "x", "glob": "../*.db" }),
            &f.work,
        );
        assert_eq!(
            check_box(&c, &f.cfg),
            BoxVerdict::OffLimits {
                path: "../*.db".into()
            }
        );
        // Blunt on purpose: `..` anywhere, even inside a name, is refused.
        let c = call("Glob", json!({ "pattern": "a..b/*.rs" }), &f.work);
        assert_eq!(
            check_box(&c, &f.cfg),
            BoxVerdict::OffLimits {
                path: "a..b/*.rs".into()
            }
        );
    }

    #[test]
    fn glob_brace_with_dotdot_is_off_limits() {
        let f = fx();
        for pat in ["{a,..}/x", "src/{a,b}/../x"] {
            let c = call("Glob", json!({ "pattern": pat }), &f.work);
            assert_eq!(
                check_box(&c, &f.cfg),
                BoxVerdict::OffLimits { path: pat.into() },
                "{pat}"
            );
        }
    }

    #[test]
    fn glob_class_before_slash_is_off_limits() {
        let f = fx();
        for pat in ["[.][.]/x", "{a,b}/x", "src/[ab]/*.rs"] {
            let c = call("Glob", json!({ "pattern": pat }), &f.work);
            assert_eq!(
                check_box(&c, &f.cfg),
                BoxVerdict::OffLimits { path: pat.into() },
                "{pat}"
            );
        }
        let c = call(
            "Grep",
            json!({ "pattern": "x", "glob": "[.][.]/*" }),
            &f.work,
        );
        assert_eq!(
            check_box(&c, &f.cfg),
            BoxVerdict::OffLimits {
                path: "[.][.]/*".into()
            }
        );
        // `{` or `[` with no `/` after it stays allowed.
        let c = call("Glob", json!({ "pattern": "src/*.{rs,md}" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn glob_simple_star_in_work_folder_is_inside() {
        let f = fx();
        let c = call("Glob", json!({ "pattern": "src/*.rs" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
        let c = call(
            "Grep",
            json!({ "pattern": "x", "glob": "src/*.rs" }),
            &f.work,
        );
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn glob_relative_prefix_into_data_dir_is_off_limits() {
        let f = fx();
        // From home the root itself already covers the data folder.
        let c = call(
            "Glob",
            json!({ "pattern": ".local/share/kronloop/*" }),
            &f.home,
        );
        assert_eq!(check_box(&c, &f.cfg), off(&f.home));
        // From the work folder through a symlink: the prefix is resolved.
        #[cfg(unix)]
        {
            symlink(&f.data, &f.work.join("d"));
            let c = call("Glob", json!({ "pattern": "d/*.db" }), &f.work);
            assert_eq!(check_box(&c, &f.cfg), off(&f.data));
            let c = call("Glob", json!({ "pattern": "d/kronbots/b2/*" }), &f.work);
            assert_eq!(check_box(&c, &f.cfg), off(&f.data.join("kronbots/b2")));
        }
        // Joined to `path`, not the cwd, and resolved (symlink followed).
        #[cfg(unix)]
        {
            let outside = f.root.join("outside");
            symlink(&f.data, &outside.join("l"));
            let c = call(
                "Glob",
                json!({ "pattern": "l/kronbots/*", "path": outside }),
                &f.work,
            );
            assert_eq!(check_box(&c, &f.cfg), off(&f.data.join("kronbots")));
        }
        let c = call("Glob", json!({ "pattern": ".ssh/*", "path": "~" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&f.home));
    }

    #[test]
    fn glob_relative_in_work_folder_is_inside() {
        let f = fx();
        for pat in [
            "**/*.rs",
            "src/*.rs",
            "src/deep/{a,b}.md",
            "Cargo.toml",
            ".git/*",
        ] {
            let c = call("Glob", json!({ "pattern": pat }), &f.work);
            assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside, "{pat}");
        }
        // The bot's own folder from the data folder's kronbots list is fine
        // when the search root is the bot's folder.
        let c = call(
            "Glob",
            json!({ "pattern": "notes/*", "path": f.bot }),
            &f.work,
        );
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
        let c = call("Grep", json!({ "pattern": "x", "glob": "*.rs" }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn grep_in_work_folder_is_inside() {
        let f = fx();
        for input in [
            json!({ "pattern": "x" }),
            json!({ "pattern": "x", "path": "." }),
            json!({ "pattern": "x", "path": f.work.join("src") }),
            json!({ "pattern": "x", "path": f.extra }),
        ] {
            let c = call("Grep", input, &f.work);
            assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
        }
    }

    #[test]
    fn ls_of_data_dir_is_off_limits() {
        let f = fx();
        let c = call("LS", json!({ "path": f.data }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&f.data));
        let kb = f.data.join("kronbots");
        let c = call("LS", json!({ "path": kb }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&kb));
        let c = call("Glob", json!({ "pattern": "*", "path": f.data }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), off(&f.data));
        // The bot's own folder stays searchable.
        let c = call("LS", json!({ "path": f.bot }), &f.work);
        assert_eq!(check_box(&c, &f.cfg), BoxVerdict::Inside);
    }

    /// A protected name inside the folders has its own reason; the same
    /// name outside them still says "outside its folders".
    #[test]
    fn protected_name_inside_is_not_outside_folders() {
        let f = fx();
        let inside = f.work.join(".git/hooks/x");
        assert_eq!(write(&f, &inside), guarded(&inside));
        let outside = f.root.join("outside/.git/hooks/x");
        assert_eq!(write(&f, &outside), ask(&outside));
        let snap = f.bot.join("memory-snapshots/.git/x");
        assert_eq!(write(&f, &snap), ask(&snap));
    }

    #[test]
    fn write_git_hook_asks() {
        let f = fx();
        // Asks whether or not `.git` exists yet.
        let hook = f.work.join(".git/hooks/pre-commit");
        assert_eq!(write(&f, &hook), guarded(&hook));
        fs::create_dir_all(f.work.join(".git/hooks")).unwrap();
        assert_eq!(
            write(&f, ".git/hooks/post-merge"),
            guarded(&f.work.join(".git/hooks/post-merge"))
        );
        assert_eq!(
            write(&f, f.work.join(".git/hooks")),
            guarded(&f.work.join(".git/hooks"))
        );
    }

    #[test]
    fn write_git_config_asks() {
        let f = fx();
        for root in [&f.work, &f.extra, &f.bot] {
            let p = root.join(".git/config");
            assert_eq!(write(&f, &p), guarded(&p));
        }
    }

    #[test]
    fn write_dot_claude_settings_asks() {
        let f = fx();
        for rel in [
            ".claude/settings.json",
            ".claude/settings.local.json",
            ".mcp.json",
            ".envrc",
            ".vscode/tasks.json",
        ] {
            let p = f.work.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
            let p = f.extra.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
        }
        let edit = call(
            "Edit",
            json!({ "file_path": ".claude/settings.json", "old_string": "a", "new_string": "b" }),
            &f.work,
        );
        assert_eq!(
            check_box(&edit, &f.cfg),
            guarded(&f.work.join(".claude/settings.json"))
        );
    }

    #[test]
    fn write_into_nested_repo_git_asks() {
        let f = fx();
        for rel in [
            "sub/lib/.git/config",
            "vendor/x/.git/hooks/pre-commit",
            "a/b/c/.claude/settings.json",
            "pkg/.vscode/tasks.json",
            "pkg/.mcp.json",
            "deep/dir/.envrc",
        ] {
            let p = f.work.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
            let p = f.extra.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
        }
    }

    #[test]
    fn write_git_objects_via_file_tool_asks() {
        let f = fx();
        fs::create_dir_all(f.work.join(".git/objects")).unwrap();
        for rel in [
            ".git/objects/ab/cdef0123",
            ".git/HEAD",
            ".git/refs/heads/main",
            ".git/info/attributes",
            ".git",
        ] {
            let p = f.work.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
        }
    }

    #[test]
    fn protected_names_case_insensitive() {
        let f = fx();
        for rel in [
            ".GIT/hooks/x",
            ".Claude/settings.json",
            ".VSCode/tasks.json",
            ".MCP.json",
            "sub/.EnvRC",
            "sub/.Git/config",
        ] {
            let p = f.work.join(rel);
            assert_eq!(write(&f, &p), guarded(&p), "{rel}");
        }
    }

    #[test]
    fn sandbox_deny_write_covers_git_redirects() {
        let f = fx();
        for d in [
            ".git/hooks",
            ".git/info",
            ".git/modules",
            ".git/objects",
            ".vscode",
        ] {
            fs::create_dir_all(f.work.join(d)).unwrap();
        }
        for file in [".git/config", ".git/commondir", ".git/HEAD", ".mcp.json"] {
            fs::write(f.work.join(file), "").unwrap();
        }
        let cfg = box_config(
            &f.home,
            &f.data,
            &f.bot,
            &f.work,
            std::slice::from_ref(&f.extra),
            std::slice::from_ref(&f.tmp),
        );
        let s = |rel: &str| f.work.join(rel).to_string_lossy().to_string();
        assert_eq!(
            sandbox_settings(&cfg)["filesystem"]["denyWrite"],
            json!([
                f.bot.join("memory-snapshots").to_string_lossy(),
                s(".git/hooks"),
                s(".git/config"),
                s(".git/commondir"),
                s(".git/info"),
                s(".git/modules"),
                s(".mcp.json"),
                s(".vscode"),
            ])
        );
        // Not all of `.git`: `git commit` in the box writes objects and refs.
        let deny = &cfg.deny_write;
        assert!(!deny.contains(&f.work.join(".git")));
        assert!(!deny.contains(&f.work.join(".git/objects")));
        assert!(!deny.contains(&f.work.join(".git/HEAD")));
    }

    #[test]
    fn write_normal_file_in_repo_is_inside() {
        let f = fx();
        fs::create_dir_all(f.work.join(".git/hooks")).unwrap();
        for rel in [
            "src/main.rs",
            ".gitignore",
            ".github/workflows/ci.yml",
            ".claudeignore",
            ".envrc.example",
            ".gitattributes",
        ] {
            assert_eq!(write(&f, f.work.join(rel)), BoxVerdict::Inside, "{rel}");
        }
        // Temp folders are not protected: Claude's sandbox lets the shell
        // write there anyway.
        assert_eq!(write(&f, f.tmp.join(".claude/x")), BoxVerdict::Inside);
    }

    #[test]
    fn sandbox_settings_deny_write_existing_protected_only() {
        let f = fx();
        fs::create_dir_all(f.work.join(".git/hooks")).unwrap();
        fs::write(f.work.join(".git/config"), "").unwrap();
        fs::create_dir_all(f.work.join(".claude")).unwrap();
        fs::write(f.extra.join(".envrc"), "").unwrap();
        fs::create_dir_all(f.tmp.join(".claude")).unwrap();
        let cfg = box_config(
            &f.home,
            &f.data,
            &f.bot,
            &f.work,
            std::slice::from_ref(&f.extra),
            std::slice::from_ref(&f.tmp),
        );
        let s = |p: PathBuf| p.to_string_lossy().to_string();
        assert_eq!(
            sandbox_settings(&cfg)["filesystem"]["denyWrite"],
            json!([
                s(f.bot.join("memory-snapshots")),
                s(f.work.join(".git/hooks")),
                s(f.work.join(".git/config")),
                s(f.work.join(".claude")),
                s(f.extra.join(".envrc")),
            ])
        );
        // The fixture's box (built before any of them existed) has only the
        // snapshots; the file-tool check asks either way.
        assert_eq!(
            sandbox_settings(&f.cfg)["filesystem"]["denyWrite"],
            json!([s(f.bot.join("memory-snapshots"))])
        );
    }

    #[test]
    fn bash_escape_asks_with_command() {
        let f = fx();
        let c = call(
            "Bash",
            json!({ "command": "git push origin main", "dangerouslyDisableSandbox": true }),
            &f.work,
        );
        assert_eq!(
            check_box(&c, &f.cfg),
            BoxVerdict::AskOutsideBox {
                command: "git push origin main".into()
            }
        );
    }

    #[test]
    fn bash_without_escape_is_inside() {
        let f = fx();
        for input in [
            json!({ "command": "cat ~/.ssh/id_rsa" }),
            json!({ "command": "touch ~/x", "dangerouslyDisableSandbox": false }),
            json!({ "command": "touch ~/x", "dangerouslyDisableSandbox": "true" }),
        ] {
            assert_eq!(
                check_box(&call("Bash", input, &f.work), &f.cfg),
                BoxVerdict::Inside
            );
        }
        // Tools without a path are not the box's business either.
        let web = call("WebFetch", json!({ "url": "https://x.y" }), &f.work);
        assert_eq!(check_box(&web, &f.cfg), BoxVerdict::Inside);
    }

    #[test]
    fn sandbox_settings_shape() {
        let f = fx();
        let s = |p: &Path| p.to_string_lossy().to_string();
        let mut deny = vec![s(&f.data)];
        deny.extend(
            NEVER_READABLE
                .iter()
                .map(|p| s(&f.home.join(p.strip_prefix("~/").unwrap()))),
        );
        assert_eq!(
            sandbox_settings(&f.cfg),
            json!({
                "enabled": true,
                "failIfUnavailable": true,
                "autoAllowBashIfSandboxed": true,
                "allowUnsandboxedCommands": true,
                "filesystem": {
                    "allowWrite": [s(&f.work), s(&f.bot), s(&f.extra)],
                    "denyRead": deny,
                    "allowRead": [s(&f.bot)],
                    "denyWrite": [s(&f.bot.join("memory-snapshots"))],
                }
            })
        );
    }

    #[test]
    fn rule_keys_round_trip_and_labels() {
        for (key, s, label, why) in [
            (
                RuleKey::OutsideFolders,
                "outside_folders",
                "Write outside its folders",
                "writes outside its folders",
            ),
            (
                RuleKey::OutsideBox,
                "outside_box",
                "Run outside its box",
                "runs a command outside its box",
            ),
            (
                RuleKey::ProtectedName,
                "protected_name",
                "Change git or tool settings",
                "changes git or tool settings",
            ),
        ] {
            assert_eq!(key.as_str(), s);
            assert_eq!(RuleKey::parse(s), Some(key.clone()));
            assert_eq!(key.label(), label);
            assert_eq!(key.why(), why);
            assert!(key.is_box_rule());
        }
        assert!(!RuleKey::PushGit.is_box_rule());
        assert_eq!(
            crate::ask::rule_verb(&RuleKey::OutsideBox, None),
            "run a command outside its box"
        );
        assert_eq!(
            crate::ask::rule_verb(&RuleKey::OutsideFolders, None),
            "write outside its folders"
        );
        assert_eq!(
            crate::ask::rule_verb(&RuleKey::ProtectedName, None),
            "change git or tool settings"
        );
    }

    #[test]
    fn box_keys_never_come_from_rules() {
        let stored = vec![
            StoredRule {
                key: "outside_folders".into(),
                enabled: true,
                pattern: None,
            },
            StoredRule {
                key: "outside_box".into(),
                enabled: true,
                pattern: None,
            },
            StoredRule {
                key: "protected_name".into(),
                enabled: true,
                pattern: None,
            },
        ];
        assert!(crate::ask::to_rules(&stored).is_empty());
        let rules: Vec<Rule> = [
            RuleKey::OutsideFolders,
            RuleKey::OutsideBox,
            RuleKey::ProtectedName,
        ]
        .into_iter()
        .map(|key| Rule {
            key,
            enabled: true,
            pattern: None,
        })
        .collect();
        let calls = [
            ToolCall {
                tool: "Bash".into(),
                input: json!({ "command": "git push", "dangerouslyDisableSandbox": true }),
                cwd: Some("/w".into()),
            },
            ToolCall {
                tool: "Write".into(),
                input: json!({ "file_path": "/etc/passwd", "content": "x" }),
                cwd: Some("/w".into()),
            },
        ];
        for c in &calls {
            assert_eq!(check(c, &rules), None);
        }
    }
}
