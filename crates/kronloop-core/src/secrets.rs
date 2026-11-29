use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::audit::AuditContext;
use crate::db::Repo;
use crate::paths::Dirs;
use crate::{CoreError, CoreResult};

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// The secret store itself could not be reached or is locked (e.g. the
    /// keyring platform is down, or the credential store is locked after a
    /// reboot). Distinct from [`SecretError::Backend`]: callers may defer a
    /// run on this, but not on a merely malformed or ambiguous entry.
    #[error("backend unavailable: {0}")]
    Unavailable(String),
    #[error("backend error: {0}")]
    Backend(String),
    #[error("secret `{0}` not found")]
    NotFound(String),
}

impl SecretError {
    /// True only when the store could not be reached or was locked — the case
    /// that defers a run (spec §12.2). A malformed or ambiguous entry is a
    /// `Backend` error and does not defer.
    pub fn is_backend_unavailable(&self) -> bool {
        matches!(self, SecretError::Unavailable(_))
    }
}

pub type SecretResult<T> = Result<T, SecretError>;

/// Storage abstraction for API keys / tokens. The production impl talks to the
/// OS keyring; tests use `InMemoryBackend`.
pub trait SecretBackend: Send + Sync {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()>;

    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>>;

    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()>;

    /// Stores `value` under `name`. Overwrites any existing entry.
    fn set(&self, name: &str, value: &str) -> SecretResult<()> {
        self.set_with_context(name, value, &AuditContext::Unknown)
    }

    /// Returns the value, or `None` if no entry exists.
    fn get(&self, name: &str) -> SecretResult<Option<String>> {
        self.get_with_context(name, &AuditContext::Unknown)
    }

    /// Removes the entry. No-op if it didn't exist.
    fn delete(&self, name: &str) -> SecretResult<()> {
        self.delete_with_context(name, &AuditContext::Unknown)
    }
}

/// In-memory backend for tests. Thread-safe.
#[derive(Debug, Default)]
pub struct InMemoryBackend {
    inner: Mutex<HashMap<String, String>>,
}

impl InMemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretBackend for InMemoryBackend {
    fn set_with_context(&self, name: &str, value: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn get_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<Option<String>> {
        Ok(self
            .inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .get(name)
            .cloned())
    }

    fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.inner
            .lock()
            .map_err(|e| SecretError::Backend(e.to_string()))?
            .remove(name);
        Ok(())
    }
}

/// Production backend backed by the OS keyring (Secret Service on Linux,
/// Keychain on macOS, Credential Manager on Windows) via the `keyring` crate.
#[derive(Debug, Clone)]
pub struct KeyringBackend {
    service: String,
}

impl KeyringBackend {
    /// Standard production constructor — service name is `"relay-secrets"`.
    pub fn new() -> Self {
        Self {
            service: "relay-secrets".to_string(),
        }
    }

    /// For tests and staging builds that want a separate namespace.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, name: &str) -> SecretResult<keyring::Entry> {
        keyring::Entry::new(&self.service, name)
            .map_err(|e| SecretError::Backend(format!("entry({name}): {e}")))
    }
}

impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretBackend for KeyringBackend {
    fn set_with_context(&self, name: &str, value: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| SecretError::Backend(format!("set({name}): {e}")))
    }

    fn get_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // The store is down or locked — a run may defer on this.
            Err(e @ (keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_))) => {
                Err(SecretError::Unavailable(format!("get({name}): {e}")))
            }
            // A malformed, too-long, invalid or ambiguous entry: the store is
            // reachable, the entry is the problem. Keep prior behaviour (the
            // run proceeds without the secret), never defer.
            Err(e) => Err(SecretError::Backend(format!("get({name}): {e}"))),
        }
    }

    fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(format!("delete({name}): {e}"))),
        }
    }
}

/// Secrets in one JSON file, `{ "NAME": "value" }`, for servers nobody logs
/// into (the keyring stays locked there). Unix: the file and every temp file
/// are created `0600`; a file that other users can read is refused. Writes
/// take an exclusive lock on `<file>.lock` and replace the file by rename, so
/// a reader sees the old or the new file, never half of one.
#[derive(Debug, Clone)]
pub struct FileBackend {
    path: PathBuf,
}

impl FileBackend {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut name = self
            .path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| "secrets.json".into());
        name.push(suffix);
        self.path.with_file_name(name)
    }

    fn backend_err(&self, what: &str, e: impl std::fmt::Display) -> SecretError {
        SecretError::Backend(format!("{what} {}: {e}", self.path.display()))
    }

    /// Refuses a file that group or others may read or change.
    #[cfg(unix)]
    fn check_mode(&self, meta: &std::fs::Metadata) -> SecretResult<()> {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(SecretError::Backend(format!(
                "secrets.json is readable by other users: run chmod 600 {}",
                self.path.display()
            )));
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn check_mode(&self, _meta: &std::fs::Metadata) -> SecretResult<()> {
        Ok(())
    }

    /// The whole map. A missing file is an empty map; a file other users can
    /// read, an unreadable file or broken JSON is a `Backend` error (never
    /// `Unavailable`: a broken file must not defer runs forever).
    fn read_all(&self) -> SecretResult<BTreeMap<String, String>> {
        let meta = match std::fs::metadata(&self.path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(self.backend_err("cannot read", e)),
        };
        self.check_mode(&meta)?;
        let text =
            std::fs::read_to_string(&self.path).map_err(|e| self.backend_err("cannot read", e))?;
        serde_json::from_str(&text).map_err(|e| self.backend_err("broken JSON in", e))
    }

    /// Writes `map` to a fresh `0600` temp file next to the secrets file and
    /// renames it over the secrets file. Call with the write lock held.
    fn write_all(&self, map: &BTreeMap<String, String>) -> SecretResult<()> {
        use std::io::Write;
        let tmp = self.sibling(".tmp");
        match std::fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(self.backend_err("cannot write", e)),
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let result = (|| {
            let mut file = options.open(&tmp)?;
            let text = serde_json::to_string_pretty(map).map_err(std::io::Error::other)?;
            file.write_all(text.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(self.backend_err("cannot write", e));
        }
        Ok(())
    }

    /// Runs a read-modify-write under the exclusive `<file>.lock`.
    fn update(
        &self,
        change: impl FnOnce(&mut BTreeMap<String, String>) -> bool,
    ) -> SecretResult<()> {
        use fs2::FileExt;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| self.backend_err("cannot write", e))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options
            .open(self.sibling(".lock"))
            .map_err(|e| self.backend_err("cannot lock", e))?;
        lock.lock_exclusive()
            .map_err(|e| self.backend_err("cannot lock", e))?;
        let result = (|| {
            let mut map = self.read_all()?;
            if change(&mut map) {
                self.write_all(&map)?;
            }
            Ok(())
        })();
        let _ = fs2::FileExt::unlock(&lock);
        result
    }
}

impl SecretBackend for FileBackend {
    fn set_with_context(&self, name: &str, value: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.update(|map| {
            map.insert(name.to_string(), value.to_string());
            true
        })
    }

    fn get_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<Option<String>> {
        Ok(self.read_all()?.remove(name))
    }

    fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
        self.update(|map| map.remove(name).is_some())
    }
}

impl<T: SecretBackend + ?Sized> SecretBackend for Box<T> {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()> {
        (**self).set_with_context(name, value, ctx)
    }

    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>> {
        (**self).get_with_context(name, ctx)
    }

    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()> {
        (**self).delete_with_context(name, ctx)
    }
}

impl<T: SecretBackend + ?Sized> SecretBackend for std::sync::Arc<T> {
    fn set_with_context(&self, name: &str, value: &str, ctx: &AuditContext) -> SecretResult<()> {
        (**self).set_with_context(name, value, ctx)
    }

    fn get_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<Option<String>> {
        (**self).get_with_context(name, ctx)
    }

    fn delete_with_context(&self, name: &str, ctx: &AuditContext) -> SecretResult<()> {
        (**self).delete_with_context(name, ctx)
    }
}

/// `settings` key that picks the secret store. Missing = `keyring`.
pub const STORE_SETTING: &str = "secrets_backend";

/// The secret store everything uses: an explicit setting, never an automatic
/// fallback (a value written to one store and read from the other would seem
/// to disappear).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreKind {
    Keyring,
    File,
}

impl StoreKind {
    /// The setting value and CLI spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            StoreKind::Keyring => "keyring",
            StoreKind::File => "file",
        }
    }

    /// Short name for messages: "system keyring" / "file".
    pub fn name(self) -> &'static str {
        match self {
            StoreKind::Keyring => "system keyring",
            StoreKind::File => "file",
        }
    }

    /// The status-bar detail when the store works.
    pub fn label(self) -> &'static str {
        match self {
            StoreKind::Keyring => "system keyring",
            StoreKind::File => "file (only you can read it)",
        }
    }

    pub fn parse(value: &str) -> CoreResult<Self> {
        match value {
            "keyring" => Ok(StoreKind::Keyring),
            "file" => Ok(StoreKind::File),
            other => Err(CoreError::Validation {
                field: STORE_SETTING.into(),
                message: format!("unknown secret store `{other}`; use keyring or file"),
            }),
        }
    }

    /// `file` is only for Unix (Linux and macOS servers).
    pub fn check_supported(self) -> CoreResult<()> {
        if self == StoreKind::File && !cfg!(unix) {
            return Err(CoreError::Config(
                "the secrets file is only for Linux and macOS servers; use the system keyring"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// The store in use, from the `secrets_backend` setting (`keyring` when unset).
pub async fn store_kind(repo: &Repo) -> CoreResult<StoreKind> {
    match repo.settings_get(STORE_SETTING).await? {
        None => Ok(StoreKind::Keyring),
        Some(value) => StoreKind::parse(&value),
    }
}

/// The raw (not audited) backend for `kind`.
///
/// Test hook (debug builds only, like `KRONLOOP_FAKE_SECRET_BACKEND`):
/// `KRONLOOP_TEST_KEYRING_FILE=<path>` makes the keyring store a secrets file
/// at that path, so CLI tests never reach the real keyring.
pub fn open_store(kind: StoreKind, dirs: &Dirs) -> CoreResult<Box<dyn SecretBackend>> {
    kind.check_supported()?;
    Ok(match kind {
        StoreKind::Keyring => {
            match keyring_stand_in(std::env::var_os("KRONLOOP_TEST_KEYRING_FILE")) {
                Some(path) => Box::new(FileBackend::new(path)),
                None => Box::new(KeyringBackend::new()),
            }
        }
        StoreKind::File => Box::new(FileBackend::new(dirs.secrets_path())),
    })
}

/// The test hook's path: always `None` in release builds, whatever is set.
fn keyring_stand_in(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        value.filter(|v| !v.is_empty()).map(PathBuf::from)
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = value;
        None
    }
}

/// The raw (not audited) backend of the store in use. Callers that read or
/// write on someone's behalf wrap it in [`crate::audit::AuditingBackend`].
pub async fn open_backend(repo: &Repo, dirs: &Dirs) -> CoreResult<Box<dyn SecretBackend>> {
    open_store(store_kind(repo).await?, dirs)
}

/// The `create` / `update` lookup [`crate::audit::AuditingBackend`] needs:
/// is `name` in `known_secret_keys`? Blocks on the pool, so it must be called
/// on a multi-thread tokio runtime.
pub fn known_name_lookup(pool: sqlx::SqlitePool) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
    Box::new(move |name: &str| {
        let pool = pool.clone();
        let name = name.to_string();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT COUNT(*) FROM known_secret_keys WHERE name = ?",
                )
                .bind(&name)
                .fetch_one(&pool)
                .await
                .map(|c| c > 0)
                .unwrap_or(false)
            })
        })
    })
}

/// The name check every secret write uses (app and CLI).
pub fn validate_name(name: &str) -> CoreResult<()> {
    if name.trim().is_empty() {
        return Err(CoreError::Validation {
            field: "name".into(),
            message: "must not be empty".into(),
        });
    }
    Ok(())
}

fn store_error(e: SecretError) -> CoreError {
    CoreError::Internal(e.to_string())
}

/// The one write path (Settings → Secrets, `kronloopctl secret set`): store
/// the value, then record the name in `known_secret_keys`.
pub async fn store_secret(
    backend: &dyn SecretBackend,
    repo: &Repo,
    name: &str,
    value: &str,
    ctx: &AuditContext,
) -> CoreResult<()> {
    validate_name(name)?;
    backend
        .set_with_context(name, value, ctx)
        .map_err(store_error)?;
    repo.record_known_secret_name(name).await
}

/// The one delete path: remove the value, then forget the name.
pub async fn remove_secret(
    backend: &dyn SecretBackend,
    repo: &Repo,
    name: &str,
    ctx: &AuditContext,
) -> CoreResult<()> {
    backend
        .delete_with_context(name, ctx)
        .map_err(store_error)?;
    repo.forget_known_secret_name(name).await
}

/// Whether a known name has a value in the store in use. Never the value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", content = "error", rename_all = "snake_case")]
pub enum SecretState {
    Set,
    Missing,
    /// The store is locked or can't be reached.
    StoreLocked,
    /// The store answered with an error for this name (broken file, bad entry).
    Error(String),
}

impl SecretState {
    pub fn of(result: &SecretResult<Option<String>>) -> Self {
        match result {
            Ok(Some(_)) => SecretState::Set,
            Ok(None) => SecretState::Missing,
            Err(e) if e.is_backend_unavailable() => SecretState::StoreLocked,
            Err(e) => SecretState::Error(e.to_string()),
        }
    }

    /// "set" / "missing" / "store locked" / "error: …".
    pub fn text(&self) -> String {
        match self {
            SecretState::Set => "set".into(),
            SecretState::Missing => "missing".into(),
            SecretState::StoreLocked => "store locked".into(),
            SecretState::Error(e) => format!("error: {e}"),
        }
    }
}

/// The state of every name in `names`, read through `backend`.
pub fn secret_states(
    backend: &dyn SecretBackend,
    names: &[String],
    ctx: &AuditContext,
) -> Vec<(String, SecretState)> {
    names
        .iter()
        .map(|name| {
            let state = SecretState::of(&backend.get_with_context(name, ctx));
            (name.clone(), state)
        })
        .collect()
}

/// What the CLI and the app show instead of a secret-named value in a job's
/// `env` (`jobs.env`).
pub const ENV_MASK: &str = "<secret>";

/// The env names that count as secrets for `job`: its `secret_keys`, its
/// Kronbot's `default_secret_keys` and every known secret name.
pub fn env_secret_names(
    job: &crate::job::Job,
    bot: Option<&crate::kronbot::Kronbot>,
    known: &[String],
) -> std::collections::BTreeSet<String> {
    let mut names: std::collections::BTreeSet<String> = known.iter().cloned().collect();
    names.extend(job.secret_keys.iter().cloned());
    if let Some(bot) = bot {
        names.extend(bot.default_secret_keys.iter().cloned());
    }
    names
}

/// [`env_secret_names`], reading the Kronbot and the known names.
pub async fn job_env_secret_names(
    repo: &Repo,
    job: &crate::job::Job,
) -> CoreResult<std::collections::BTreeSet<String>> {
    let known = repo.list_known_secret_names().await?;
    let bot = match job.kronbot_id.as_deref() {
        Some(id) => repo.get_kronbot(id).await.ok(),
        None => None,
    };
    Ok(env_secret_names(job, bot.as_ref(), &known))
}

/// `job` with every secret-named env value replaced by [`ENV_MASK`].
pub fn mask_job_env(
    job: &crate::job::Job,
    names: &std::collections::BTreeSet<String>,
) -> crate::job::Job {
    let mut out = job.clone();
    if let Some(env) = out.env.as_mut() {
        for (key, value) in env.iter_mut() {
            if names.contains(key) {
                *value = ENV_MASK.to_string();
            }
        }
    }
    out
}

/// [`mask_job_env`] for anything shown outside the database (CLI output, the
/// app's UI): reads the names first.
pub async fn masked_job(repo: &Repo, job: &crate::job::Job) -> CoreResult<crate::job::Job> {
    Ok(mask_job_env(job, &job_env_secret_names(repo, job).await?))
}

/// The secret-named env keys that hold a plain (non-empty) value.
pub fn plain_env_values<'a>(
    job: &'a crate::job::Job,
    names: &std::collections::BTreeSet<String>,
) -> Vec<(&'a str, &'a str)> {
    job.env
        .iter()
        .flatten()
        .filter(|(k, v)| names.contains(k.as_str()) && !v.is_empty())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect()
}

/// Puts the stored value back for every env entry of `sent` that is
/// [`ENV_MASK`], so a save of a masked job never writes the mask over a real
/// value. A masked entry with no stored value is refused: secret values are
/// set in Settings → Secrets, not in the job.
pub fn unmask_env(
    sent: &mut BTreeMap<String, String>,
    stored: Option<&BTreeMap<String, String>>,
) -> CoreResult<()> {
    for (key, value) in sent.iter_mut() {
        if value != ENV_MASK {
            continue;
        }
        match stored.and_then(|s| s.get(key)) {
            Some(real) => *value = real.clone(),
            None => {
                return Err(CoreError::Validation {
                    field: "env".into(),
                    message: format!(
                        "`{key}` has no stored value; set secret values in Settings → Secrets"
                    ),
                })
            }
        }
    }
    Ok(())
}

/// What [`switch_store`] did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SwitchReport {
    pub from: StoreKind,
    pub to: StoreKind,
    /// False when `to` was already in use (nothing changed).
    pub changed: bool,
    /// Names copied to the new store (`--move`).
    pub moved: Vec<String>,
    /// Names that could not be copied, with why. The switch happens anyway.
    pub not_moved: Vec<(String, String)>,
}

/// Switches the store in use to `to` (`kronloopctl secret backend`, and
/// `setup`). With `move_secrets`, every name in `known_secret_keys` is copied
/// from the old store to the new one; nothing is deleted from the old store.
/// One audit row (`secrets_backend`) names the old and new store, never values;
/// the copies go through audited backends, so each read and write has its row.
pub async fn switch_store(
    repo: &Repo,
    dirs: &Dirs,
    sink: std::sync::Arc<dyn crate::audit::AuditSink>,
    ctx: &AuditContext,
    to: StoreKind,
    move_secrets: bool,
) -> CoreResult<SwitchReport> {
    switch_store_with(repo, sink, ctx, to, move_secrets, |kind| {
        open_store(kind, dirs)
    })
    .await
}

/// [`switch_store`] with the store opener passed in (tests).
async fn switch_store_with(
    repo: &Repo,
    sink: std::sync::Arc<dyn crate::audit::AuditSink>,
    ctx: &AuditContext,
    to: StoreKind,
    move_secrets: bool,
    open: impl Fn(StoreKind) -> CoreResult<Box<dyn SecretBackend>>,
) -> CoreResult<SwitchReport> {
    to.check_supported()?;
    let from = store_kind(repo).await?;
    let mut report = SwitchReport {
        from,
        to,
        changed: from != to,
        moved: Vec::new(),
        not_moved: Vec::new(),
    };
    if !report.changed {
        return Ok(report);
    }
    if move_secrets {
        use crate::audit::AuditingBackend;
        let names = repo.list_known_secret_names().await?;
        let old = AuditingBackend::new(open(from)?, sink.clone(), Box::new(|_| true));
        let new = AuditingBackend::new(open(to)?, sink.clone(), Box::new(|_| true));
        for name in names {
            match old.get_with_context(&name, ctx) {
                Ok(Some(value)) => match new.set_with_context(&name, &value, ctx) {
                    Ok(()) => report.moved.push(name),
                    Err(e) => report.not_moved.push((name, format!("write failed: {e}"))),
                },
                Ok(None) => report
                    .not_moved
                    .push((name, format!("not set in the {}", from.name()))),
                Err(e) => report.not_moved.push((name, format!("read failed: {e}"))),
            }
        }
    }
    repo.settings_set(STORE_SETTING, to.as_str()).await?;
    let mut detail = serde_json::json!({
        "from": from.as_str(),
        "to": to.as_str(),
        "moved": report.moved.len(),
        "not_moved": report.not_moved.iter().map(|(n, _)| n).collect::<Vec<_>>(),
    });
    if let AuditContext::Cli { agent } = ctx {
        detail["cli_agent"] = serde_json::Value::String(agent.clone());
    }
    let event = crate::audit::AuditEvent {
        ts: chrono::Utc::now(),
        action: "secrets_backend".into(),
        key_name: None,
        principal: "local".into(),
        context: ctx.clone(),
        detail: Some(detail),
        success: true,
        error: None,
    };
    if let Err(e) = sink.record(event) {
        tracing::warn!(error = %e, "secrets_backend audit emit failed");
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_set_get_roundtrip() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("value"));
    }

    #[test]
    fn unmask_env_keeps_stored_values_and_refuses_new_masked_keys() {
        let stored: BTreeMap<String, String> = [
            ("TOKEN".to_string(), "real".to_string()),
            ("PLAIN".to_string(), "old".to_string()),
        ]
        .into();
        let mut sent: BTreeMap<String, String> = [
            ("TOKEN".to_string(), ENV_MASK.to_string()),
            ("PLAIN".to_string(), "new".to_string()),
        ]
        .into();
        unmask_env(&mut sent, Some(&stored)).unwrap();
        assert_eq!(sent["TOKEN"], "real");
        assert_eq!(sent["PLAIN"], "new");

        let mut sent: BTreeMap<String, String> =
            [("NEW_KEY".to_string(), ENV_MASK.to_string())].into();
        let err = unmask_env(&mut sent, Some(&stored))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Settings → Secrets"), "{err}");
        assert!(unmask_env(&mut sent, None).is_err());
    }

    #[test]
    fn in_memory_get_missing_returns_none() {
        let backend = InMemoryBackend::new();
        assert!(backend.get("MISSING").unwrap().is_none());
    }

    #[test]
    fn in_memory_set_overwrites() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "first").unwrap();
        backend.set("KEY", "second").unwrap();
        assert_eq!(backend.get("KEY").unwrap().as_deref(), Some("second"));
    }

    #[test]
    fn in_memory_delete_removes_entry() {
        let backend = InMemoryBackend::new();
        backend.set("KEY", "value").unwrap();
        backend.delete("KEY").unwrap();
        assert!(backend.get("KEY").unwrap().is_none());
    }

    #[test]
    fn in_memory_delete_missing_is_noop() {
        let backend = InMemoryBackend::new();
        backend.delete("NEVER").unwrap();
    }

    #[test]
    fn default_get_calls_get_with_context_unknown() {
        use crate::audit::AuditContext;

        struct Spy {
            inner: InMemoryBackend,
            ctx_seen: Mutex<Option<String>>,
        }

        impl SecretBackend for Spy {
            fn set_with_context(
                &self,
                name: &str,
                value: &str,
                _ctx: &AuditContext,
            ) -> SecretResult<()> {
                self.inner.set(name, value)
            }
            fn get_with_context(
                &self,
                name: &str,
                ctx: &AuditContext,
            ) -> SecretResult<Option<String>> {
                *self.ctx_seen.lock().unwrap() = Some(ctx.kind_str().to_string());
                self.inner.get(name)
            }
            fn delete_with_context(&self, name: &str, _ctx: &AuditContext) -> SecretResult<()> {
                self.inner.delete(name)
            }
        }

        let spy = Spy {
            inner: InMemoryBackend::new(),
            ctx_seen: Mutex::new(None),
        };
        spy.set("K", "v").unwrap();
        let _ = spy.get("K").unwrap();
        assert_eq!(spy.ctx_seen.lock().unwrap().as_deref(), Some("unknown"));
    }

    fn file_backend(dir: &tempfile::TempDir) -> FileBackend {
        FileBackend::new(dir.path().join("secrets.json"))
    }

    #[test]
    fn file_roundtrip_overwrite_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let backend = file_backend(&dir);
        backend.set("A", "one").unwrap();
        backend.set("B", "two").unwrap();
        backend.set("A", "three").unwrap();
        assert_eq!(backend.get("A").unwrap().as_deref(), Some("three"));
        assert_eq!(backend.get("B").unwrap().as_deref(), Some("two"));
        backend.delete("A").unwrap();
        assert!(backend.get("A").unwrap().is_none());
        backend.delete("NEVER").unwrap();
        // A second backend on the same file sees the same values.
        assert_eq!(file_backend(&dir).get("B").unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn file_missing_is_no_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let backend = file_backend(&dir);
        assert!(backend.get("A").unwrap().is_none());
        backend.delete("A").unwrap();
        assert!(
            !backend.path().exists(),
            "a delete of nothing writes no file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_created_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let backend = file_backend(&dir);
        backend.set("A", "one").unwrap();
        let mode = std::fs::metadata(backend.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let lock = std::fs::metadata(dir.path().join("secrets.json.lock")).unwrap();
        assert_eq!(lock.permissions().mode() & 0o777, 0o600);
        assert!(!dir.path().join("secrets.json.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn file_readable_by_others_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let backend = file_backend(&dir);
        backend.set("A", "one").unwrap();
        std::fs::set_permissions(backend.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        for result in [backend.get("A").map(|_| ()), backend.set("B", "two")] {
            match result {
                Err(SecretError::Backend(msg)) => {
                    assert!(msg.contains("secrets.json is readable by other users: run chmod 600"));
                }
                other => panic!("expected Backend, got {other:?}"),
            }
        }
        // The refused set did not write.
        std::fs::set_permissions(backend.path(), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(backend.get("B").unwrap().is_none());
    }

    #[test]
    fn file_broken_json_is_backend_not_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let backend = file_backend(&dir);
        backend.set("A", "one").unwrap();
        std::fs::write(backend.path(), "{ not json").unwrap();
        let err = backend.get("A").unwrap_err();
        assert!(matches!(err, SecretError::Backend(_)), "{err:?}");
        assert!(!err.is_backend_unavailable());
        assert!(matches!(
            backend.set("B", "x"),
            Err(SecretError::Backend(_))
        ));
        // A non-string value is broken too.
        std::fs::write(backend.path(), r#"{"A": 1}"#).unwrap();
        assert!(matches!(backend.get("A"), Err(SecretError::Backend(_))));
    }

    #[test]
    fn file_concurrent_writers_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    // Each writer opens its own backend, as the app, CLI and
                    // runner do.
                    let backend = FileBackend::new(path);
                    for i in 0..10 {
                        backend
                            .set(&format!("K{t}_{i}"), &format!("v{t}_{i}"))
                            .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let backend = FileBackend::new(path);
        for t in 0..8 {
            for i in 0..10 {
                assert_eq!(
                    backend.get(&format!("K{t}_{i}")).unwrap(),
                    Some(format!("v{t}_{i}"))
                );
            }
        }
    }

    fn temp_dirs(dir: &tempfile::TempDir) -> Dirs {
        let d = dir.path().to_path_buf();
        Dirs {
            prompts: d.join("prompts"),
            logs: d.join("logs"),
            runs: d.join("runs"),
            backups: d.join("backups"),
            kronbots: d.join("kronbots"),
            data: d,
        }
    }

    #[tokio::test]
    async fn store_setting_is_honoured() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = temp_dirs(&dir);
        let repo = Repo::open_in_memory().await.unwrap();
        assert_eq!(store_kind(&repo).await.unwrap(), StoreKind::Keyring);
        repo.settings_set(STORE_SETTING, "vault").await.unwrap();
        assert!(matches!(
            store_kind(&repo).await,
            Err(CoreError::Validation { .. })
        ));
        repo.settings_set(STORE_SETTING, "file").await.unwrap();
        #[cfg(unix)]
        {
            let backend = open_backend(&repo, &dirs).await.unwrap();
            backend.set("A", "one").unwrap();
            // It wrote the data dir's secrets file, not the keyring.
            let file = FileBackend::new(dirs.secrets_path());
            assert_eq!(file.get("A").unwrap().as_deref(), Some("one"));
        }
        #[cfg(not(unix))]
        {
            let err = open_backend(&repo, &dirs).await.err().unwrap();
            assert!(err
                .to_string()
                .contains("the secrets file is only for Linux and macOS servers"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn store_and_remove_keep_known_names_in_sync() {
        let repo = Repo::open_in_memory().await.unwrap();
        let backend = InMemoryBackend::new();
        let ctx = AuditContext::Cli { agent: "t".into() };
        assert!(matches!(
            store_secret(&backend, &repo, "  ", "v", &ctx).await,
            Err(CoreError::Validation { .. })
        ));
        store_secret(&backend, &repo, "TOKEN", "v", &ctx)
            .await
            .unwrap();
        assert_eq!(repo.list_known_secret_names().await.unwrap(), vec!["TOKEN"]);
        let states = secret_states(&backend, &["TOKEN".into(), "OTHER".into()], &ctx);
        assert_eq!(states[0].1, SecretState::Set);
        assert_eq!(states[1].1, SecretState::Missing);
        remove_secret(&backend, &repo, "TOKEN", &ctx).await.unwrap();
        assert!(repo.list_known_secret_names().await.unwrap().is_empty());
        assert!(backend.get("TOKEN").unwrap().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn switch_store_moves_copies_and_audits() {
        use crate::audit::{AuditSink, InMemoryAuditSink};
        let dir = tempfile::tempdir().unwrap();
        let dirs = temp_dirs(&dir);
        let repo = Repo::open_in_memory().await.unwrap();
        // Start on the file store with one value and one name without a value.
        repo.settings_set(STORE_SETTING, "file").await.unwrap();
        FileBackend::new(dirs.secrets_path())
            .set("A", "one")
            .unwrap();
        repo.record_known_secret_name("A").await.unwrap();
        repo.record_known_secret_name("B").await.unwrap();
        let sink = std::sync::Arc::new(InMemoryAuditSink::new());
        let dyn_sink: std::sync::Arc<dyn AuditSink> = sink.clone();
        let ctx = AuditContext::Cli { agent: "t".into() };
        // Same store: nothing happens.
        let same = switch_store(&repo, &dirs, dyn_sink.clone(), &ctx, StoreKind::File, true)
            .await
            .unwrap();
        assert!(!same.changed);
        assert!(sink.events().is_empty());
        // A plain switch (no move: the keyring is never opened).
        let report = switch_store(&repo, &dirs, dyn_sink, &ctx, StoreKind::Keyring, false)
            .await
            .unwrap();
        assert!(report.changed && report.moved.is_empty());
        assert_eq!(store_kind(&repo).await.unwrap(), StoreKind::Keyring);
        let row = sink.events().pop().unwrap();
        assert_eq!(row.action, "secrets_backend");
        assert_eq!(row.context.kind_str(), "cli");
        let detail = row.detail.unwrap();
        assert_eq!(detail["from"], "file");
        assert_eq!(detail["to"], "keyring");
        assert_eq!(detail["cli_agent"], "t");
        assert!(!detail.to_string().contains("one"), "no values in the row");
        // Nothing was deleted from the old store.
        assert_eq!(
            FileBackend::new(dirs.secrets_path())
                .get("A")
                .unwrap()
                .as_deref(),
            Some("one")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn switch_store_move_copies_lists_misses_and_keeps_old() {
        use crate::audit::{AuditSink, InMemoryAuditSink};
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::open_in_memory().await.unwrap();
        let keyring = Arc::new(InMemoryBackend::new());
        keyring.set("A", "one").unwrap();
        repo.record_known_secret_name("A").await.unwrap();
        repo.record_known_secret_name("B").await.unwrap();
        let file_path = dir.path().join("secrets.json");
        let open = |kind: StoreKind| -> CoreResult<Box<dyn SecretBackend>> {
            Ok(match kind {
                StoreKind::Keyring => Box::new(keyring.clone()),
                StoreKind::File => Box::new(FileBackend::new(&file_path)),
            })
        };
        let sink = Arc::new(InMemoryAuditSink::new());
        let dyn_sink: Arc<dyn AuditSink> = sink.clone();
        let ctx = AuditContext::Cli { agent: "t".into() };
        let report = switch_store_with(&repo, dyn_sink, &ctx, StoreKind::File, true, open)
            .await
            .unwrap();
        assert_eq!(report.moved, vec!["A"]);
        assert_eq!(report.not_moved.len(), 1);
        assert_eq!(report.not_moved[0].0, "B");
        assert_eq!(store_kind(&repo).await.unwrap(), StoreKind::File);
        assert_eq!(
            FileBackend::new(&file_path).get("A").unwrap().as_deref(),
            Some("one")
        );
        assert_eq!(
            keyring.get("A").unwrap().as_deref(),
            Some("one"),
            "old kept"
        );
        let events = sink.events();
        assert_eq!(events.last().unwrap().action, "secrets_backend");
        assert!(events.iter().all(|e| e.context.kind_str() == "cli"));
    }

    #[test]
    fn keyring_stand_in_is_debug_only() {
        let set = keyring_stand_in(Some("/tmp/x.json".into()));
        // Release builds ignore the hook: the real keyring is always used.
        assert_eq!(set.is_some(), cfg!(debug_assertions));
        assert!(keyring_stand_in(None).is_none());
        assert!(keyring_stand_in(Some("".into())).is_none());
    }

    /// Round-trip through the real OS keyring. Skipped in CI / when no keyring
    /// is available (e.g. headless container) — `set()` returns Backend(...) and
    /// the test reports skip rather than failing. Run locally with a desktop
    /// session to actually exercise the path.
    #[test]
    fn keyring_roundtrip_when_available() {
        let backend = KeyringBackend::with_service("relay-secrets-test");
        let key = format!("KRONLOOP_TEST_{}", std::process::id());
        match backend.set(&key, "abc123") {
            Ok(()) => {
                let got = backend.get(&key).expect("get after set");
                assert_eq!(got.as_deref(), Some("abc123"));
                backend.delete(&key).expect("cleanup");
                assert!(backend.get(&key).expect("get after delete").is_none());
            }
            Err(SecretError::Backend(msg)) => {
                eprintln!("skipping keyring test (no backend available): {msg}");
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
}
