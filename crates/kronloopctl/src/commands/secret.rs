//! `kronloopctl secret list|set|delete|backend`: the same store, write path
//! and audit rows as the app's Settings → Secrets.
use crate::cli::SecretCmd;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::AuditingBackend;
use kronloop_core::secrets::{self, SecretBackend, StoreKind};
use std::io::{BufRead, IsTerminal, Read, Write};

pub async fn run(rt: &Runtime, cmd: SecretCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        SecretCmd::List => list(rt, json).await,
        SecretCmd::Set { name } => set(rt, &name, json).await,
        SecretCmd::Delete { name, yes } => delete(rt, &name, yes, json).await,
        SecretCmd::Adopt { job, all, yes } => {
            super::secret_adopt::run(rt, job.as_deref(), all, yes, json).await
        }
        SecretCmd::Backend {
            store: None,
            move_secrets,
            yes,
        } => {
            if move_secrets || yes {
                return Err(usage("--move and --yes need a store: keyring or file"));
            }
            show_backend(rt, json).await
        }
        SecretCmd::Backend {
            store: Some(store),
            move_secrets,
            yes,
        } => switch(rt, StoreKind::parse(&store)?, move_secrets, yes, json).await,
    }
}

fn usage(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UsageError::new(message))
}

/// The store in use, wrapped so every read and write gets its audit row
/// (CLI context, `--agent`).
pub(crate) async fn audited(
    rt: &Runtime,
) -> anyhow::Result<AuditingBackend<Box<dyn SecretBackend>>> {
    Ok(AuditingBackend::new(
        secrets::open_backend(&rt.repo, &rt.dirs).await?,
        rt.audit_sink.clone(),
        secrets::known_name_lookup(rt.repo.pool.clone()),
    ))
}

/// "system keyring" / "file (<path>)".
pub(crate) fn describe(kind: StoreKind, rt: &Runtime) -> String {
    match kind {
        StoreKind::Keyring => kind.name().into(),
        StoreKind::File => format!("file ({})", rt.dirs.secrets_path().display()),
    }
}

async fn list(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let kind = secrets::store_kind(&rt.repo).await?;
    let names = rt.repo.list_known_secret_names().await?;
    let backend = audited(rt).await?;
    let states = secrets::secret_states(&backend, &names, &rt.ctx);
    if json {
        let rows: Vec<serde_json::Value> = states
            .iter()
            .map(|(name, state)| {
                let mut row = serde_json::to_value(state).unwrap_or_default();
                row["name"] = serde_json::Value::String(name.clone());
                row
            })
            .collect();
        let out = serde_json::json!({ "store": kind.as_str(), "secrets": rows });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    println!("store: {}", describe(kind, rt));
    if states.is_empty() {
        println!("no secrets");
    }
    let width = states.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    for (name, state) in &states {
        println!("{name:width$}  {}", state.text());
    }
    Ok(())
}

async fn set(rt: &Runtime, name: &str, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("setting a secret")?;
    let name = name.trim();
    secrets::validate_name(name)?;
    let value = read_value(name)?;
    if value.is_empty() {
        return Err(usage("refusing an empty value"));
    }
    let kind = secrets::store_kind(&rt.repo).await?;
    let backend = audited(rt).await?;
    secrets::store_secret(&backend, &rt.repo, name, &value, &rt.ctx).await?;
    if json {
        println!(
            "{}",
            serde_json::json!({ "name": name, "store": kind.as_str(), "set": true })
        );
    } else {
        println!("set {name} in the {}", kind.name());
    }
    Ok(())
}

async fn delete(rt: &Runtime, name: &str, yes: bool, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("deleting a secret")?;
    let name = name.trim();
    secrets::validate_name(name)?;
    let kind = secrets::store_kind(&rt.repo).await?;
    if !yes && !confirm(&format!("Delete {name} from the {}?", kind.name()))? {
        return Err(usage("refusing to delete without --yes"));
    }
    let backend = audited(rt).await?;
    secrets::remove_secret(&backend, &rt.repo, name, &rt.ctx).await?;
    if json {
        println!(
            "{}",
            serde_json::json!({ "name": name, "store": kind.as_str(), "deleted": true })
        );
    } else {
        println!("deleted {name} from the {}", kind.name());
    }
    Ok(())
}

async fn show_backend(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let kind = secrets::store_kind(&rt.repo).await?;
    if json {
        let mut out = serde_json::json!({ "store": kind.as_str() });
        if kind == StoreKind::File {
            out["path"] = serde_json::Value::String(rt.dirs.secrets_path().display().to_string());
        }
        println!("{out}");
    } else {
        println!("{}", describe(kind, rt));
    }
    Ok(())
}

pub(crate) async fn switch(
    rt: &Runtime,
    to: StoreKind,
    move_secrets: bool,
    yes: bool,
    json: bool,
) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("changing the secret store")?;
    to.check_supported()?;
    let from = secrets::store_kind(&rt.repo).await?;
    if from == to {
        if json {
            println!(
                "{}",
                serde_json::json!({ "store": to.as_str(), "changed": false })
            );
        } else {
            println!("already using the {}", describe(to, rt));
        }
        return Ok(());
    }
    let names = rt.repo.list_known_secret_names().await?;
    // What will happen, before asking.
    eprintln!(
        "Switch the secret store from the {} to the {}.",
        describe(from, rt),
        describe(to, rt)
    );
    if move_secrets && !names.is_empty() {
        eprintln!(
            "Copy {} secret(s) to the new store: {}. Nothing is deleted from the old store.",
            names.len(),
            names.join(", ")
        );
    } else if !names.is_empty() {
        eprintln!(
            "{} known secret(s) stay in the {} and will be missing until set again; add --move to copy them.",
            names.len(),
            from.name()
        );
    }
    if !yes && !confirm("Continue?")? {
        return Err(usage("refusing to change the secret store without --yes"));
    }
    let report = secrets::switch_store(
        &rt.repo,
        &rt.dirs,
        rt.audit_sink.clone(),
        &rt.ctx,
        to,
        move_secrets,
    )
    .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!("secret store: {}", describe(to, rt));
    if !report.moved.is_empty() {
        println!("copied: {}", report.moved.join(", "));
    }
    for (name, why) in &report.not_moved {
        println!("not copied: {name} ({why}); set it with `kronloopctl secret set {name}`");
    }
    if move_secrets && !report.moved.is_empty() {
        match from {
            StoreKind::Keyring => println!(
                "The copies in the system keyring (service relay-secrets) are still there; \
                 remove them with your keyring app if you no longer need them."
            ),
            StoreKind::File => println!(
                "The old file {} is still there; delete it if you no longer need it.",
                rt.dirs.secrets_path().display()
            ),
        }
    }
    println!("Restart the Kronloop app if it is open, so it uses the new store.");
    Ok(())
}

/// The value for `secret set`: a hidden prompt on a terminal, otherwise all
/// of stdin without its final line break.
pub(crate) fn read_value(name: &str) -> anyhow::Result<String> {
    if std::io::stdin().is_terminal() {
        return prompt_hidden(&format!("Value for {name}: "));
    }
    let mut value = String::new();
    std::io::stdin().read_to_string(&mut value)?;
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    Ok(value)
}

/// A y/N question on a terminal; `false` when stdin is not a terminal.
pub(crate) fn confirm(question: &str) -> anyhow::Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// Reads one line from the terminal with echo off. The terminal settings
/// come back on every path: a normal return, an error or a panic (the
/// [`hidden::HiddenInput`] guard), and Ctrl-C (a SIGINT handler that restores them and
/// exits 130).
#[cfg(unix)]
fn prompt_hidden(prompt: &str) -> anyhow::Result<String> {
    let _hidden = hidden::HiddenInput::new(libc::STDIN_FILENO)?;
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

#[cfg(unix)]
pub(crate) mod hidden {
    use std::cell::UnsafeCell;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    /// The terminal settings of `fd` now.
    fn read_termios(fd: libc::c_int) -> std::io::Result<libc::termios> {
        // SAFETY: termios is plain data; tcgetattr fills it for a valid fd.
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut term) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(term)
    }

    /// The hidden prompt's state: the SIGINT handler is armed before echo
    /// goes off, and on drop echo comes back before the handler is removed
    /// (fields drop in order), so Ctrl-C finds echo on or a handler that
    /// turns it on.
    pub(crate) struct HiddenInput {
        _echo: EchoOff,
        _sigint: RestoreOnSigint,
    }

    impl HiddenInput {
        pub(crate) fn new(fd: libc::c_int) -> std::io::Result<Self> {
            let original = read_termios(fd)?;
            let sigint = RestoreOnSigint::arm(fd, original)?;
            let echo = EchoOff::new(fd, original)?;
            Ok(Self {
                _echo: echo,
                _sigint: sigint,
            })
        }
    }

    /// Echo off on `fd` until dropped; drop puts `original` back, also when
    /// the prompt fails or panics.
    pub(crate) struct EchoOff {
        fd: libc::c_int,
        original: libc::termios,
    }

    impl EchoOff {
        pub(crate) fn new(fd: libc::c_int, original: libc::termios) -> std::io::Result<Self> {
            let mut term = original;
            term.c_lflag &= !libc::ECHO;
            term.c_lflag |= libc::ECHONL;
            // SAFETY: valid fd and a termios read from it.
            if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &term) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { fd, original })
        }
    }

    impl Drop for EchoOff {
        fn drop(&mut self) {
            // SAFETY: restores the settings read before echo went off.
            unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.original) };
        }
    }

    /// The settings the SIGINT handler restores. Written only while the
    /// handler is not armed; the handler reads it only after `ARMED`.
    struct Saved(UnsafeCell<std::mem::MaybeUninit<libc::termios>>);
    // SAFETY: see the access rule on `Saved`.
    unsafe impl Sync for Saved {}

    static SAVED: Saved = Saved(UnsafeCell::new(std::mem::MaybeUninit::uninit()));
    static SAVED_FD: AtomicI32 = AtomicI32::new(-1);
    static ARMED: AtomicBool = AtomicBool::new(false);

    /// Only async-signal-safe calls: tcsetattr, write, _exit.
    extern "C" fn on_sigint(_sig: libc::c_int) {
        if ARMED.load(Ordering::SeqCst) {
            let fd = SAVED_FD.load(Ordering::SeqCst);
            // SAFETY: SAVED was written before ARMED was set.
            unsafe {
                libc::tcsetattr(fd, libc::TCSANOW, (*SAVED.0.get()).as_ptr());
                libc::write(libc::STDERR_FILENO, b"\n".as_ptr().cast(), 1);
            }
        }
        // SAFETY: _exit is async-signal-safe.
        unsafe { libc::_exit(130) };
    }

    /// While alive, Ctrl-C restores `original` on `fd` and exits 130. Drop
    /// puts the previous SIGINT action back.
    pub(crate) struct RestoreOnSigint {
        previous: libc::sigaction,
    }

    impl RestoreOnSigint {
        pub(crate) fn arm(fd: libc::c_int, original: libc::termios) -> std::io::Result<Self> {
            // SAFETY: the handler is not armed, so nothing reads SAVED now.
            unsafe { (*SAVED.0.get()).write(original) };
            SAVED_FD.store(fd, Ordering::SeqCst);
            ARMED.store(true, Ordering::SeqCst);
            // SAFETY: sigaction is plain data; a valid handler and signal.
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t;
            unsafe { libc::sigemptyset(&mut action.sa_mask) };
            let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(libc::SIGINT, &action, &mut previous) } != 0 {
                ARMED.store(false, Ordering::SeqCst);
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { previous })
        }
    }

    impl Drop for RestoreOnSigint {
        fn drop(&mut self) {
            // SAFETY: puts back the action saved in `arm`.
            unsafe { libc::sigaction(libc::SIGINT, &self.previous, std::ptr::null_mut()) };
            ARMED.store(false, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::Mutex;

        /// The SIGINT action is process-wide: one test at a time.
        static SERIAL: Mutex<()> = Mutex::new(());

        fn sigint_handler() -> libc::sighandler_t {
            let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut now) },
                0
            );
            now.sa_sigaction
        }

        /// A pseudo-terminal: (master, slave). The slave is a real terminal,
        /// so tcgetattr/tcsetattr work without one attached to the test.
        fn pty() -> (libc::c_int, libc::c_int) {
            // SAFETY: plain libc pty calls; every result is checked.
            unsafe {
                let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
                assert!(master >= 0, "posix_openpt");
                assert_eq!(libc::grantpt(master), 0);
                assert_eq!(libc::unlockpt(master), 0);
                let name = libc::ptsname(master);
                assert!(!name.is_null());
                let slave = libc::open(name, libc::O_RDWR | libc::O_NOCTTY);
                assert!(slave >= 0, "open slave");
                (master, slave)
            }
        }

        fn lflag(fd: libc::c_int) -> libc::tcflag_t {
            let mut term: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(fd, &mut term) }, 0);
            term.c_lflag
        }

        #[test]
        fn echo_and_sigint_action_come_back_on_drop() {
            let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let (master, slave) = pty();
            let before = sigint_handler();
            assert_ne!(lflag(slave) & libc::ECHO, 0);
            {
                let _guard = HiddenInput::new(slave).unwrap();
                assert_eq!(lflag(slave) & libc::ECHO, 0);
                assert_eq!(
                    sigint_handler(),
                    on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t
                );
            }
            assert_ne!(lflag(slave) & libc::ECHO, 0);
            assert_eq!(sigint_handler(), before);
            assert!(!ARMED.load(Ordering::SeqCst));
            unsafe {
                libc::close(slave);
                libc::close(master);
            }
        }

        #[test]
        fn echo_comes_back_on_a_panic() {
            let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let (master, slave) = pty();
            let result = std::panic::catch_unwind(|| {
                let _guard = HiddenInput::new(slave).unwrap();
                panic!("prompt failed");
            });
            assert!(result.is_err());
            assert_ne!(lflag(slave) & libc::ECHO, 0);
            unsafe {
                libc::close(slave);
                libc::close(master);
            }
        }

        #[test]
        fn not_a_terminal_is_an_error_and_changes_nothing() {
            let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let before = sigint_handler();
            let mut fds = [0; 2];
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            assert!(HiddenInput::new(fds[0]).is_err());
            assert_eq!(sigint_handler(), before);
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
        }
    }
}

#[cfg(not(unix))]
fn prompt_hidden(_prompt: &str) -> anyhow::Result<String> {
    Err(usage(
        "no hidden prompt on this system; pipe the value on stdin instead",
    ))
}
