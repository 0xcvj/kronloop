//! Run manifest and content-addressed before-copies (spec §6.2).
//!
//! At run start, under the bot lock and before the CLI starts, Kronloop
//! writes `run/<run_id>/manifest.json` (a hash per file under `memory/`) and
//! makes sure a before-copy of every file exists in
//! `memory-snapshots/objects/<sha256>`. Each content is stored once, so an
//! unchanged file costs no new object. The manifest stays open until the
//! post-run commit marks it `committed`; an open manifest found later belongs
//! to a run whose runner died (the crash window).
//!
//! Nothing here follows a symlink or opens a non-regular file: every entry is
//! checked with `symlink_metadata` first, so a planted FIFO is never opened.

use super::limits::MAX_FILE_BYTES;
use crate::kronbot::memory::{open_nofollow, read_optional, safe_write};
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunManifest {
    pub run_id: String,
    pub runner_pid: u32,
    /// Epoch ms.
    pub runner_started_at: i64,
    /// Path relative to `memory/` (`/`-separated) → SHA-256 of its bytes.
    /// A file over `MAX_FILE_BYTES` is not read; its entry is
    /// `oversize-<len>-<mtime ns>` instead.
    pub files: BTreeMap<String, String>,
    pub committed: bool,
    /// Paths a commit could not put back (refused or failed). While any is
    /// listed the manifest stays open and `mark_committed` refuses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
    /// Failed put-back attempts so far. At [`MAX_PUT_BACK_FAILURES`] the
    /// automatic retries stop; the owner's `memory recover` tries once more.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub put_back_failures: u32,
}

/// After this many failed put-backs of one manifest the retries stop.
pub const MAX_PUT_BACK_FAILURES: u32 = 3;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl RunManifest {
    /// The automatic retries have stopped for this manifest.
    pub fn put_back_capped(&self) -> bool {
        self.put_back_failures >= MAX_PUT_BACK_FAILURES
    }
}

/// The owner asks for one more try: a capped manifest gets one attempt
/// left (a new failure caps it again).
pub fn allow_one_more_put_back(dirs: &Dirs, bot_id: &str, run_id: &str) -> CoreResult<()> {
    let mut manifest = read_manifest(dirs, bot_id, run_id)?;
    if manifest.put_back_capped() {
        manifest.put_back_failures = MAX_PUT_BACK_FAILURES - 1;
        write_manifest(dirs, bot_id, &manifest)?;
    }
    Ok(())
}

/// Folders deeper than this are not walked (flagged instead).
const MAX_DEPTH: usize = 8;
/// At most this many entries are looked at in one walk.
const MAX_ENTRIES: usize = 20_000;

/// What a walk found at one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Content {
    Text(String),
    /// Over the size cap or not UTF-8: never loaded, never parsed.
    Unreadable(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub hash: String,
    pub content: Content,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Scan {
    pub files: BTreeMap<String, Found>,
    /// Paths that are not regular files (symlinks, FIFOs, a folder named
    /// `x.md`, a name that is not UTF-8, too deep). `"."` is the memory
    /// folder itself.
    pub odd: Vec<String>,
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn invalid(field: &str, message: impl Into<String>) -> CoreError {
    CoreError::Validation {
        field: field.into(),
        message: message.into(),
    }
}

fn one_component(field: &str, value: &str) -> CoreResult<()> {
    let mut parts = Path::new(value).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(invalid(field, format!("`{value}` is not one plain name"))),
    }
}

fn is_sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `base/<parts…>`, refusing any part that is a symlink or not a directory.
/// `base` itself must be a real directory. With `create`, missing parts are
/// created; without it a missing part is an io `NotFound` error.
pub(crate) fn real_dir(base: &Path, parts: &[&str], create: bool) -> CoreResult<PathBuf> {
    let refuse = |p: &Path| -> CoreError {
        std::io::Error::other(format!("{} is not a regular directory", p.display())).into()
    };
    match std::fs::symlink_metadata(base) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        Ok(_) => return Err(refuse(base)),
        Err(e) => return Err(e.into()),
    }
    let mut path = base.to_path_buf();
    for part in parts {
        one_component("path", part)?;
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            Ok(_) => return Err(refuse(&path)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::create_dir(&path)?
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

fn objects_dir(dirs: &Dirs, bot_id: &str, create: bool) -> CoreResult<PathBuf> {
    one_component("bot_id", bot_id)?;
    real_dir(
        &dirs.kronbot_dir(bot_id),
        &["memory-snapshots", "objects"],
        create,
    )
}

/// Stores `text` once under `objects/<sha256>` and returns the hash. An
/// object that already exists is not written again.
pub(crate) fn store_object(dirs: &Dirs, bot_id: &str, text: &str) -> CoreResult<String> {
    let sha = sha256_hex(text.as_bytes());
    let path = objects_dir(dirs, bot_id, true)?.join(&sha);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => return Ok(sha),
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&path)?,
        Ok(_) => {
            return Err(
                std::io::Error::other(format!("{} is not a regular file", path.display())).into(),
            )
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    safe_write(&path, text)?;
    Ok(sha)
}

/// The path of an object (for a revision's `snapshot_path`).
pub(crate) fn object_path(dirs: &Dirs, bot_id: &str, sha: &str) -> CoreResult<PathBuf> {
    if !is_sha(sha) {
        return Err(invalid("sha", "not a sha256 hex string"));
    }
    Ok(objects_dir(dirs, bot_id, true)?.join(sha))
}

/// Walks the memory folder without following links. With `remove_links`,
/// a symlink is removed (the link, never its target) and reported in `odd`;
/// a memory folder that is itself a symlink is replaced by an empty folder.
pub(crate) fn scan(root: &Path, remove_links: bool) -> CoreResult<Scan> {
    let mut out = Scan::default();
    match std::fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
        Ok(m) if m.file_type().is_symlink() => {
            if remove_links {
                std::fs::remove_file(root)?;
                std::fs::create_dir_all(root)?;
            }
            out.odd.push(".".into());
            return Ok(out);
        }
        Ok(m) if !m.is_dir() => {
            out.odd.push(".".into());
            return Ok(out);
        }
        Ok(_) => {}
    }
    // Resolved once: every folder walked and every file opened must still
    // resolve inside it (a folder swapped for a link mid-walk is refused).
    let canon = std::fs::canonicalize(root)?;
    let mut seen = 0usize;
    walk(root, &canon, "", 0, remove_links, &mut seen, &mut out)?;
    Ok(out)
}

/// True when `path` (an existing folder) still resolves inside `canon`.
pub(crate) fn resolves_inside(path: &Path, canon: &Path) -> bool {
    std::fs::canonicalize(path).is_ok_and(|p| p.starts_with(canon))
}

fn walk(
    dir: &Path,
    canon: &Path,
    prefix: &str,
    depth: usize,
    remove_links: bool,
    seen: &mut usize,
    out: &mut Scan,
) -> CoreResult<()> {
    let join = |name: &str| {
        if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        }
    };
    if !resolves_inside(dir, canon) {
        out.odd
            .push(if prefix.is_empty() { "." } else { prefix }.into());
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            out.odd
                .push(if prefix.is_empty() { "." } else { prefix }.into());
            return Ok(());
        }
    };
    let mut names: Vec<std::ffi::OsString> = entries.flatten().map(|e| e.file_name()).collect();
    names.sort();
    for os_name in names {
        *seen += 1;
        let Some(name) = os_name.to_str().map(str::to_string) else {
            out.odd.push(join(&os_name.to_string_lossy()));
            continue;
        };
        if name.starts_with('.') && name.ends_with(".kronloop-tmp") {
            continue;
        }
        let rel = join(&name);
        if *seen > MAX_ENTRIES {
            out.odd.push(rel);
            continue;
        }
        let path = dir.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            out.odd.push(rel);
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            if remove_links {
                tracing::warn!("removing symlink planted at {}", path.display());
                std::fs::remove_file(&path)?;
            }
            out.odd.push(rel);
        } else if ft.is_dir() {
            if name.ends_with(".md") || depth + 1 >= MAX_DEPTH {
                out.odd.push(rel);
            } else {
                walk(&path, canon, &rel, depth + 1, remove_links, seen, out)?;
            }
        } else if !ft.is_file() {
            out.odd.push(rel);
        } else if meta.len() > MAX_FILE_BYTES {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.files.insert(
                rel,
                Found {
                    hash: format!("oversize-{}-{mtime}", meta.len()),
                    content: Content::Unreadable("over the size cap"),
                },
            );
        } else {
            match read_capped(&path, canon) {
                Some(bytes) => {
                    let hash = sha256_hex(&bytes);
                    let content = match String::from_utf8(bytes) {
                        Ok(text) => Content::Text(text),
                        Err(_) => Content::Unreadable("not UTF-8"),
                    };
                    out.files.insert(rel, Found { hash, content });
                }
                None => out.odd.push(rel),
            }
        }
    }
    Ok(())
}

/// Reads a regular file (no link, no FIFO) of at most `MAX_FILE_BYTES`,
/// and only when, right after the open, its folder still resolves inside
/// `canon` (the resolved memory root).
fn read_capped(path: &Path, canon: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = open_nofollow(path).ok()?;
    if !file.metadata().ok()?.is_file() || !resolves_inside(path.parent()?, canon) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES).then_some(bytes)
}

fn run_dir(dirs: &Dirs, bot_id: &str, run_id: &str, create: bool) -> CoreResult<PathBuf> {
    one_component("bot_id", bot_id)?;
    one_component("run_id", run_id)?;
    real_dir(&dirs.kronbot_dir(bot_id), &["run", run_id], create)
}

fn write_manifest(dirs: &Dirs, bot_id: &str, manifest: &RunManifest) -> CoreResult<()> {
    let path = run_dir(dirs, bot_id, &manifest.run_id, true)?.join("manifest.json");
    let json =
        serde_json::to_string_pretty(manifest).map_err(|e| CoreError::Internal(e.to_string()))?;
    safe_write(&path, &json)
}

fn read_manifest(dirs: &Dirs, bot_id: &str, run_id: &str) -> CoreResult<RunManifest> {
    let path = run_dir(dirs, bot_id, run_id, false)?.join("manifest.json");
    let text = read_optional(&path)?
        .ok_or_else(|| invalid("run_id", format!("run `{run_id}` has no manifest")))?;
    serde_json::from_str(&text)
        .map_err(|e| CoreError::Internal(format!("manifest of run {run_id}: {e}")))
}

/// Writes the manifest of a run that is about to start: a before-copy of
/// every readable file first, then `run/<run_id>/manifest.json`.
pub fn open(dirs: &Dirs, bot_id: &str, run_id: &str) -> CoreResult<RunManifest> {
    open_at(dirs, bot_id, run_id, chrono::Utc::now().timestamp_millis())
}

pub(crate) fn open_at(
    dirs: &Dirs,
    bot_id: &str,
    run_id: &str,
    now_ms: i64,
) -> CoreResult<RunManifest> {
    one_component("bot_id", bot_id)?;
    one_component("run_id", run_id)?;
    let found = scan(&dirs.kronbot_memory_dir(bot_id), false)?;
    let mut files = BTreeMap::new();
    for (rel, f) in found.files {
        if let Content::Text(text) = &f.content {
            store_object(dirs, bot_id, text)?;
        }
        files.insert(rel, f.hash);
    }
    let manifest = RunManifest {
        run_id: run_id.to_string(),
        runner_pid: std::process::id(),
        runner_started_at: now_ms,
        files,
        committed: false,
        unresolved: vec![],
        put_back_failures: 0,
    };
    write_manifest(dirs, bot_id, &manifest)?;
    Ok(manifest)
}

/// Sets (or with `None` removes) one file's hash in an open manifest. Used
/// by `memory_write`, which records its own revision at the call, so the
/// post-run commit sees that file as unchanged.
pub fn update_hash(
    dirs: &Dirs,
    bot_id: &str,
    run_id: &str,
    rel: &str,
    sha: Option<&str>,
) -> CoreResult<()> {
    let mut manifest = read_manifest(dirs, bot_id, run_id)?;
    match sha {
        Some(sha) => {
            manifest.files.insert(rel.to_string(), sha.to_string());
        }
        None => {
            manifest.files.remove(rel);
        }
    }
    write_manifest(dirs, bot_id, &manifest)
}

/// Closes the manifest. Refused (`Validation`) while it lists unresolved
/// paths: those must be retried by the next commit of this manifest.
pub fn mark_committed(dirs: &Dirs, bot_id: &str, run_id: &str) -> CoreResult<()> {
    let mut manifest = read_manifest(dirs, bot_id, run_id)?;
    if !manifest.unresolved.is_empty() {
        return Err(invalid(
            "manifest",
            format!(
                "run `{run_id}` has paths that could not be put back: {}",
                manifest.unresolved.join(", ")
            ),
        ));
    }
    manifest.committed = true;
    write_manifest(dirs, bot_id, &manifest)
}

/// A commit that put everything back: closed, nothing unresolved.
pub(crate) fn close(dirs: &Dirs, bot_id: &str, run_id: &str) -> CoreResult<()> {
    let mut manifest = read_manifest(dirs, bot_id, run_id)?;
    manifest.unresolved.clear();
    manifest.committed = true;
    write_manifest(dirs, bot_id, &manifest)
}

/// A commit that left `keep` unresolved: the manifest stays open, every
/// other path takes the hash it has on disk now (so a retry does not record
/// it twice; its before-copy is stored), and `keep` keeps its run-start hash.
pub(crate) fn rebase_unresolved(
    dirs: &Dirs,
    bot_id: &str,
    run_id: &str,
    keep: &std::collections::BTreeSet<String>,
) -> CoreResult<()> {
    let mut manifest = read_manifest(dirs, bot_id, run_id)?;
    let found = scan(&dirs.kronbot_memory_dir(bot_id), false)?;
    let mut files = BTreeMap::new();
    for (rel, f) in found.files {
        if keep.contains(&rel) {
            continue;
        }
        if let Content::Text(text) = &f.content {
            store_object(dirs, bot_id, text)?;
        }
        files.insert(rel, f.hash);
    }
    for rel in keep {
        if let Some(h) = manifest.files.get(rel) {
            files.insert(rel.clone(), h.clone());
        }
    }
    manifest.files = files;
    manifest.unresolved = keep.iter().cloned().collect();
    manifest.put_back_failures += 1;
    manifest.committed = false;
    write_manifest(dirs, bot_id, &manifest)
}

/// Manifests not yet committed, oldest first. A manifest that cannot be
/// read or parsed is skipped with a warning.
pub fn list_open(dirs: &Dirs, bot_id: &str) -> CoreResult<Vec<RunManifest>> {
    one_component("bot_id", bot_id)?;
    let runs = match real_dir(&dirs.kronbot_dir(bot_id), &["run"], false) {
        Ok(p) => p,
        Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&runs)?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let is_dir = std::fs::symlink_metadata(entry.path())
            .map(|m| m.is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false);
        if !is_dir {
            continue;
        }
        let path = entry.path().join("manifest.json");
        match read_optional(&path) {
            Ok(Some(text)) => match serde_json::from_str::<RunManifest>(&text) {
                Ok(m) if !m.committed && m.run_id == name => out.push(m),
                Ok(_) => {}
                Err(e) => tracing::warn!("unreadable manifest {}: {e}", path.display()),
            },
            Ok(None) => {}
            Err(e) => tracing::warn!("unreadable manifest {}: {e}", path.display()),
        }
    }
    out.sort_by(|a, b| (a.runner_started_at, &a.run_id).cmp(&(b.runner_started_at, &b.run_id)));
    Ok(out)
}

/// The before-copy stored under `sha`, `None` when there is none.
pub fn read_object(dirs: &Dirs, bot_id: &str, sha: &str) -> CoreResult<Option<String>> {
    if !is_sha(sha) {
        return Ok(None);
    }
    let dir = match objects_dir(dirs, bot_id, false) {
        Ok(p) => p,
        Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    read_optional(&dir.join(sha))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::index::test_support::Fixture;

    fn object_count(f: &Fixture) -> usize {
        std::fs::read_dir(f.dirs.kronbot_objects_dir(&f.bot.id))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn open_writes_objects_then_manifest() {
        let f = Fixture::new().await;
        std::fs::write(f.memory_dir().join("playbook.md"), "- be brief\n").unwrap();
        let m = open(&f.dirs, &f.bot.id, "run-1").unwrap();
        let sha = sha256_hex(b"- be brief\n");
        assert_eq!(m.files.get("playbook.md"), Some(&sha));
        assert!(!m.committed);
        assert_eq!(
            read_object(&f.dirs, &f.bot.id, &sha).unwrap().as_deref(),
            Some("- be brief\n")
        );
        let on_disk = f
            .dirs
            .kronbot_run_dir(&f.bot.id, "run-1")
            .join("manifest.json");
        let back: RunManifest =
            serde_json::from_str(&std::fs::read_to_string(on_disk).unwrap()).unwrap();
        assert_eq!(back, m);
        assert_eq!(list_open(&f.dirs, &f.bot.id).unwrap(), vec![m.clone()]);
        update_hash(
            &f.dirs,
            &f.bot.id,
            "run-1",
            "playbook.md",
            Some(&"0".repeat(64)),
        )
        .unwrap();
        update_hash(&f.dirs, &f.bot.id, "run-1", "facts/x.md", None).unwrap();
        mark_committed(&f.dirs, &f.bot.id, "run-1").unwrap();
        assert!(list_open(&f.dirs, &f.bot.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn unchanged_file_costs_no_new_object() {
        let f = Fixture::new().await;
        std::fs::write(f.memory_dir().join("playbook.md"), "- one\n").unwrap();
        std::fs::write(
            f.memory_dir().join("projects/a.md"),
            "---\nid: prj-a-0001\n---\n",
        )
        .unwrap();
        let before = object_count(&f);
        open(&f.dirs, &f.bot.id, "run-1").unwrap();
        let first = object_count(&f);
        assert!(first >= before + 2);
        open(&f.dirs, &f.bot.id, "run-2").unwrap();
        assert_eq!(object_count(&f), first);
        std::fs::write(f.memory_dir().join("playbook.md"), "- two\n").unwrap();
        open(&f.dirs, &f.bot.id, "run-3").unwrap();
        assert_eq!(object_count(&f), first + 1);
    }

    #[tokio::test]
    async fn bad_ids_are_refused() {
        let f = Fixture::new().await;
        assert!(open(&f.dirs, &f.bot.id, "../x").is_err());
        assert!(open(&f.dirs, &f.bot.id, "a/b").is_err());
        assert_eq!(read_object(&f.dirs, &f.bot.id, "../../etc").unwrap(), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scan_never_opens_a_fifo_or_follows_a_link() {
        let f = Fixture::new().await;
        let root = f.memory_dir();
        let fifo = root.join("facts/pipe.md");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.md"), "x").unwrap();
        std::fs::remove_dir(root.join("people")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("people")).unwrap();
        let s = scan(&root, true).unwrap();
        assert!(s.odd.contains(&"facts/pipe.md".to_string()));
        assert!(s.odd.contains(&"people".to_string()));
        assert!(!root.join("people").exists());
        assert!(outside.path().join("secret.md").exists());
        assert!(s.files.keys().all(|k| !k.starts_with("people")));
    }
}
