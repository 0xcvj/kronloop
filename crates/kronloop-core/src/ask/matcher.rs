//! The ask-first rule matcher (spec §4.2): pure, no database, no I/O.
//!
//! A seatbelt, not a wall (spec §8): it reads the command text, not its
//! intent, so a script, `python -c`, `eval` or a command built from
//! variables gets past it. `check` must stay far under the hook's 50 ms.

use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use super::shell;

/// Longest `Match::summary`, in characters.
const SUMMARY_MAX_CHARS: usize = 500;

/// A rule's stored key (Global Constraints of the plan).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RuleKey {
    DeleteFolders,
    PushGit,
    SendMessages,
    SpendMoney,
    RunAsAdmin,
    InstallSoftware,
    /// An owner's own command prefix; the string is the rule's id.
    Custom(String),
    /// A boxed job's file tool writes outside its folders (Boxed spec
    /// §4.4). Never stored in `ask_rules` and never returned by `check`:
    /// `boxing::check_box` raises it.
    OutsideFolders,
    /// A boxed job's shell command asks to run outside its box
    /// (`dangerouslyDisableSandbox`). Like `OutsideFolders`, only
    /// `boxing::check_box` raises it.
    OutsideBox,
    /// A boxed job's file tool writes to a protected name (`.git`,
    /// `.claude`, `.vscode`, `.mcp.json`, `.envrc`) inside its folders.
    /// Like `OutsideFolders`, only `boxing::check_box` raises it.
    ProtectedName,
}

impl RuleKey {
    /// The stored key: `delete_folders`, …, `custom:<id>`.
    pub fn as_str(&self) -> String {
        match self {
            RuleKey::DeleteFolders => "delete_folders".into(),
            RuleKey::PushGit => "push_git".into(),
            RuleKey::SendMessages => "send_messages".into(),
            RuleKey::SpendMoney => "spend_money".into(),
            RuleKey::RunAsAdmin => "run_as_admin".into(),
            RuleKey::InstallSoftware => "install_software".into(),
            RuleKey::Custom(id) => format!("custom:{id}"),
            RuleKey::OutsideFolders => "outside_folders".into(),
            RuleKey::OutsideBox => "outside_box".into(),
            RuleKey::ProtectedName => "protected_name".into(),
        }
    }

    pub fn parse(s: &str) -> Option<RuleKey> {
        Some(match s {
            "delete_folders" => RuleKey::DeleteFolders,
            "push_git" => RuleKey::PushGit,
            "send_messages" => RuleKey::SendMessages,
            "spend_money" => RuleKey::SpendMoney,
            "run_as_admin" => RuleKey::RunAsAdmin,
            "install_software" => RuleKey::InstallSoftware,
            "outside_folders" => RuleKey::OutsideFolders,
            "outside_box" => RuleKey::OutsideBox,
            "protected_name" => RuleKey::ProtectedName,
            _ => {
                let id = s.strip_prefix("custom:")?;
                if id.is_empty() {
                    return None;
                }
                RuleKey::Custom(id.to_string())
            }
        })
    }

    /// The name shown on cards and in logs. A custom rule's label is its
    /// pattern, which the key does not hold: callers show `Rule::pattern`
    /// for it; this returns the generic "Own pattern".
    pub fn label(&self) -> &str {
        match self {
            RuleKey::DeleteFolders => "Delete folders",
            RuleKey::PushGit => "Push to git",
            RuleKey::SendMessages => "Send messages or mail",
            RuleKey::SpendMoney => "Spend money",
            RuleKey::RunAsAdmin => "Run as admin",
            RuleKey::InstallSoftware => "Install or remove software",
            RuleKey::Custom(_) => "Own pattern",
            RuleKey::OutsideFolders => "Write outside its folders",
            RuleKey::OutsideBox => "Run outside its box",
            RuleKey::ProtectedName => "Change git or tool settings",
        }
    }

    /// The "why" words: "This deletes a folder".
    pub fn why(&self) -> &str {
        match self {
            RuleKey::DeleteFolders => "deletes a folder",
            RuleKey::PushGit => "pushes to a remote",
            RuleKey::SendMessages => "sends a message",
            RuleKey::SpendMoney => "spends money",
            RuleKey::RunAsAdmin => "runs as admin",
            RuleKey::InstallSoftware => "installs or removes software",
            RuleKey::Custom(_) => "matches your rule",
            RuleKey::OutsideFolders => "writes outside its folders",
            RuleKey::OutsideBox => "runs a command outside its box",
            RuleKey::ProtectedName => "changes git or tool settings",
        }
    }

    /// Position in the key list; `check` tries rules in this order.
    fn rank(&self) -> u8 {
        match self {
            RuleKey::DeleteFolders => 0,
            RuleKey::PushGit => 1,
            RuleKey::SendMessages => 2,
            RuleKey::SpendMoney => 3,
            RuleKey::RunAsAdmin => 4,
            RuleKey::InstallSoftware => 5,
            RuleKey::Custom(_) => 6,
            RuleKey::OutsideFolders => 7,
            RuleKey::OutsideBox => 8,
            RuleKey::ProtectedName => 9,
        }
    }

    /// The three box keys: they apply whenever a job is boxed, are not in
    /// `ask_rules` and can't be switched off.
    pub fn is_box_rule(&self) -> bool {
        matches!(
            self,
            RuleKey::OutsideFolders | RuleKey::OutsideBox | RuleKey::ProtectedName
        )
    }
}

/// One rule as the store hands it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub key: RuleKey,
    pub enabled: bool,
    /// The command prefix of a `Custom` rule; unused by built-in rules.
    pub pattern: Option<String>,
}

/// A tool call as Claude's hook reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub tool: String,
    pub input: serde_json::Value,
    pub cwd: Option<PathBuf>,
}

impl ToolCall {
    /// From Claude's `PreToolUse` hook input (`tool_name`, `tool_input`,
    /// `cwd`). `None` without a `tool_name`.
    pub fn from_hook_json(v: &serde_json::Value) -> Option<ToolCall> {
        let tool = v.get("tool_name")?.as_str()?.to_string();
        let input = v
            .get("tool_input")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let cwd = v
            .get("cwd")
            .and_then(|c| c.as_str())
            .filter(|c| !c.is_empty())
            .map(PathBuf::from);
        Some(ToolCall { tool, input, cwd })
    }
}

/// The rule a call matched and what to show the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub rule: RuleKey,
    /// The command (Bash), the file path (file tools) or the tool name and
    /// its first string argument (MCP); at most 500 characters.
    pub summary: String,
}

/// The first enabled rule that matches `call`, in the order of the key
/// list (custom rules last, in the order given).
pub fn check(call: &ToolCall, rules: &[Rule]) -> Option<Match> {
    let mut enabled: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.enabled && !r.key.is_box_rule())
        .collect();
    enabled.sort_by_key(|r| r.key.rank());
    if enabled.is_empty() {
        return None;
    }
    let kind = Kind::of(call);
    enabled.into_iter().find_map(|r| {
        kind.matching(r, call).map(|summary| Match {
            rule: r.key.clone(),
            summary,
        })
    })
}

/// Hex SHA-256 of `tool`, a newline, and the canonical JSON of the input
/// (keys sorted, runs of whitespace inside strings collapsed to one space).
pub fn input_hash(call: &ToolCall) -> String {
    let mut text = String::with_capacity(call.tool.len() + 64);
    text.push_str(&call.tool);
    text.push('\n');
    canonical(&call.input, &mut text);
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn canonical(v: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match v {
        Value::String(s) => {
            let mut text = String::with_capacity(s.len());
            let mut in_run = false;
            for ch in s.chars() {
                if ch.is_whitespace() {
                    if !in_run {
                        text.push(' ');
                    }
                    in_run = true;
                } else {
                    text.push(ch);
                    in_run = false;
                }
            }
            out.push_str(&Value::String(text).to_string());
        }
        Value::Array(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (n, k) in keys.into_iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(&map[k], out);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The summary of a non-Bash call: the file path, or the MCP tool name and
/// its first string argument.
fn summary(call: &ToolCall) -> String {
    let full = match ToolKind::of(call) {
        ToolKind::File => file_path_field(call).unwrap_or_default().to_string(),
        ToolKind::Mcp => match first_string(&call.input) {
            Some(arg) => format!("{} {arg}", call.tool),
            None => call.tool.clone(),
        },
        ToolKind::Bash | ToolKind::Other => call.tool.clone(),
    };
    full.chars().take(SUMMARY_MAX_CHARS).collect()
}

/// The summary of a Bash call: the simple commands that matched, words
/// single-spaced (and quoted where a shell reader needs it), joined by
/// `; `, so the risky part is never cut off. When something was left out
/// (other simple commands, or the cut at 500 characters), it ends with
/// ` … (full command: <N> characters)`. At most 500 characters.
fn bash_summary(command: &str, hits: &[&Cmd], total: usize) -> String {
    let shown = hits
        .iter()
        .map(|c| {
            c.raw
                .iter()
                .map(|w| quote_word(w))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("; ");
    let fits = shown.chars().count() <= SUMMARY_MAX_CHARS;
    if fits && hits.len() == total {
        return shown;
    }
    let marker = format!(" … (full command: {} characters)", command.chars().count());
    let room = SUMMARY_MAX_CHARS.saturating_sub(marker.chars().count());
    let mut out: String = shown.chars().take(room).collect();
    out.push_str(&marker);
    out
}

/// A word as a shell reader would type it: wrapped in single quotes when
/// it is empty or holds whitespace, quotes or shell syntax, with `'`
/// written as `'\''`.
fn quote_word(word: &str) -> String {
    let needs = word.is_empty()
        || word.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | '`'
                        | '$'
                        | ';'
                        | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '*'
                        | '?'
                        | '\\'
                )
        });
    if !needs {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn first_string(v: &serde_json::Value) -> Option<&str> {
    v.as_object()?.values().find_map(|v| v.as_str())
}

fn str_field<'a>(call: &'a ToolCall, key: &str) -> Option<&'a str> {
    call.input.get(key)?.as_str()
}

fn file_path_field(call: &ToolCall) -> Option<&str> {
    str_field(call, "file_path").or_else(|| str_field(call, "notebook_path"))
}

enum ToolKind {
    Bash,
    /// Claude's file-writing tools.
    File,
    /// `mcp__<server>__<tool>`.
    Mcp,
    Other,
}

impl ToolKind {
    fn of(call: &ToolCall) -> ToolKind {
        match call.tool.as_str() {
            "Bash" => ToolKind::Bash,
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => ToolKind::File,
            t if t.starts_with("mcp__") => ToolKind::Mcp,
            _ => ToolKind::Other,
        }
    }
}

/// A simple command with its prefixes (`sudo`, `env A=1`, …) skipped and
/// its command word reduced to the last path part.
struct Cmd {
    /// All words as the splitter gave them, prefixes included (summary).
    raw: Vec<String>,
    words: Vec<String>,
    /// A `sudo`, `doas` or `pkexec` prefix was skipped.
    admin: bool,
}

impl Cmd {
    fn name(&self) -> &str {
        self.words.first().map(String::as_str).unwrap_or("")
    }

    fn args(&self) -> &[String] {
        self.words.get(1..).unwrap_or(&[])
    }

    /// `(subcommand, its args)` for git, past git's global options.
    fn git_sub(&self) -> Option<(&str, &[String])> {
        if self.name() != "git" {
            return None;
        }
        let args = self.args();
        let mut i = 0;
        while let Some(a) = args.get(i) {
            if !a.starts_with('-') {
                return Some((a.as_str(), &args[i + 1..]));
            }
            let takes_value = matches!(
                a.as_str(),
                "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
            );
            i += if takes_value { 2 } else { 1 };
        }
        None
    }
}

/// What kind of call this is, parsed once for all rules.
enum Kind {
    Bash { command: String, cmds: Vec<Cmd> },
    File(Option<PathBuf>),
    Mcp { server: String, name: String },
    Other,
}

impl Kind {
    fn of(call: &ToolCall) -> Kind {
        match ToolKind::of(call) {
            ToolKind::Bash => {
                let command = str_field(call, "command").unwrap_or_default();
                let cmds = shell::simple_commands(command)
                    .into_iter()
                    .map(|raw| {
                        let start = shell::command_start(&raw);
                        let mut words = raw[start.at..].to_vec();
                        if let Some(first) = words.first_mut() {
                            *first = shell::basename(first).to_string();
                        }
                        Cmd {
                            raw,
                            words,
                            admin: start.admin,
                        }
                    })
                    .collect();
                Kind::Bash {
                    command: command.to_string(),
                    cmds,
                }
            }
            ToolKind::File => Kind::File(
                file_path_field(call).and_then(|p| resolve(Path::new(p), call.cwd.as_deref())),
            ),
            ToolKind::Mcp => {
                let rest = &call.tool["mcp__".len()..];
                let (server, name) = rest.split_once("__").unwrap_or((rest, ""));
                Kind::Mcp {
                    server: server.to_lowercase(),
                    name: name.to_lowercase(),
                }
            }
            ToolKind::Other => Kind::Other,
        }
    }

    /// The summary when `rule` matches this call.
    fn matching(&self, rule: &Rule, call: &ToolCall) -> Option<String> {
        if let Kind::Bash { command, cmds } = self {
            let hits: Vec<&Cmd> = cmds.iter().filter(|c| bash_matches(rule, c)).collect();
            return (!hits.is_empty()).then(|| bash_summary(command, &hits, cmds.len()));
        }
        self.matches(rule).then(|| summary(call))
    }

    fn matches(&self, rule: &Rule) -> bool {
        match self {
            Kind::Bash { cmds, .. } => cmds.iter().any(|c| bash_matches(rule, c)),
            Kind::File(Some(path)) => rule.key == RuleKey::RunAsAdmin && is_system_path(path),
            Kind::File(None) | Kind::Other => false,
            Kind::Mcp { server, name } => match rule.key {
                RuleKey::SendMessages => contains_any(
                    name,
                    &["send", "post", "reply", "publish", "create_message"],
                ),
                RuleKey::SpendMoney => {
                    contains_any(server, &["stripe", "revenuecat", "paypal", "mollie"])
                        && contains_any(name, &["charge", "refund", "pay", "purchase", "invoice"])
                }
                _ => false,
            },
        }
    }
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

fn bash_matches(rule: &Rule, c: &Cmd) -> bool {
    match &rule.key {
        RuleKey::DeleteFolders => deletes_folder(c),
        RuleKey::PushGit => {
            c.git_sub().is_some_and(|(sub, _)| sub == "push")
                || (c.name() == "gh"
                    && matches!(
                        (
                            c.args().first().map(String::as_str),
                            c.args().get(1).map(String::as_str)
                        ),
                        (Some("repo"), Some("delete")) | (Some("release"), Some("create"))
                    ))
        }
        RuleKey::SendMessages => matches!(c.name(), "mail" | "mailx" | "sendmail" | "mutt"),
        RuleKey::SpendMoney => false,
        RuleKey::RunAsAdmin => c.admin || matches!(c.name(), "sudo" | "doas" | "su" | "pkexec"),
        RuleKey::InstallSoftware => installs_software(c),
        RuleKey::Custom(_) => custom_matches(rule.pattern.as_deref(), c),
        RuleKey::OutsideFolders | RuleKey::OutsideBox | RuleKey::ProtectedName => false,
    }
}

/// `-r`, `-Rf`, `-fdx`: a short-option cluster holding one of `letters`.
fn short_has(arg: &str, letters: &[char]) -> bool {
    arg.len() > 1
        && arg.starts_with('-')
        && !arg.starts_with("--")
        && arg[1..].chars().any(|ch| letters.contains(&ch))
}

fn deletes_folder(c: &Cmd) -> bool {
    let args = c.args();
    match c.name() {
        "rm" => args
            .iter()
            .take_while(|a| *a != "--")
            .any(|a| a == "--recursive" || short_has(a, &['r', 'R'])),
        "rmdir" => true,
        "find" => {
            args.iter().any(|a| a == "-delete")
                || args.windows(2).any(|w| {
                    matches!(w[0].as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")
                        && shell::basename(&w[1]) == "rm"
                })
        }
        _ => c.git_sub().is_some_and(|(sub, rest)| {
            sub == "clean" && rest.iter().any(|a| short_has(a, &['d', 'x']))
        }),
    }
}

/// The first argument that is not an option, skipping the values of the
/// options in `takes_value`.
fn first_word<'a>(args: &'a [String], takes_value: &[&str]) -> Option<&'a str> {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        let is_option = a.len() > 1 && (a.starts_with('-') || a.starts_with('+'));
        if !is_option {
            return Some(a.as_str());
        }
        i += if takes_value.contains(&a.as_str()) {
            2
        } else {
            1
        };
    }
    None
}

fn installs_software(c: &Cmd) -> bool {
    let args = c.args();
    let has = |flags: &[&str]| args.iter().any(|a| flags.contains(&a.as_str()));
    let sub_in = |takes_value: &[&str], subs: &[&str]| {
        first_word(args, takes_value).is_some_and(|s| subs.contains(&s))
    };
    let global = || has(&["-g", "--global", "--location=global"]);
    match c.name() {
        "apt" | "apt-get" | "aptitude" => sub_in(
            &["-o", "-t", "-c"],
            &[
                "install",
                "remove",
                "purge",
                "upgrade",
                "full-upgrade",
                "dist-upgrade",
                "autoremove",
                "reinstall",
            ],
        ),
        "dpkg" => has(&[
            "-i",
            "--install",
            "-r",
            "--remove",
            "-P",
            "--purge",
            "--unpack",
        ]),
        "snap" => sub_in(&[], &["install", "remove", "refresh", "revert"]),
        "flatpak" => sub_in(&[], &["install", "uninstall", "remove", "update"]),
        "brew" => sub_in(
            &[],
            &[
                "install",
                "uninstall",
                "remove",
                "rm",
                "reinstall",
                "upgrade",
            ],
        ),
        "npm" => {
            global()
                && sub_in(
                    &["--prefix"],
                    &[
                        "install",
                        "i",
                        "in",
                        "add",
                        "uninstall",
                        "remove",
                        "rm",
                        "r",
                        "un",
                        "update",
                        "up",
                        "upgrade",
                        "link",
                    ],
                )
        }
        "pnpm" => {
            global()
                && sub_in(
                    &["-C", "--dir"],
                    &[
                        "add",
                        "install",
                        "i",
                        "remove",
                        "rm",
                        "uninstall",
                        "un",
                        "update",
                        "up",
                        "upgrade",
                        "link",
                    ],
                )
        }
        "yarn" => {
            let mut words = args.iter().filter(|a| !a.starts_with('-'));
            words.next().is_some_and(|w| w == "global")
                && words
                    .next()
                    .is_some_and(|w| matches!(w.as_str(), "add" | "remove" | "upgrade"))
        }
        "pip" | "pip3" => sub_in(&[], &["install"]) && has(&["--user"]),
        "python" | "python3" => {
            // `python -m pip install --user x`
            args.windows(2)
                .position(|w| w[0] == "-m" && matches!(w[1].as_str(), "pip" | "pip3"))
                .is_some_and(|at| {
                    let rest = &args[at + 2..];
                    first_word(rest, &[]) == Some("install") && rest.iter().any(|a| a == "--user")
                })
        }
        "pipx" => sub_in(&[], &["install", "uninstall", "upgrade"]),
        "uv" => {
            let mut words = args.iter().filter(|a| !a.starts_with('-'));
            words.next().is_some_and(|w| w == "tool")
                && words.next().is_some_and(|w| w == "install")
        }
        "cargo" => sub_in(&[], &["install", "uninstall"]),
        _ => false,
    }
}

/// An owner's pattern matches when its words are the command's leading
/// words (after the prefixes are skipped).
fn custom_matches(pattern: Option<&str>, c: &Cmd) -> bool {
    let Some(pattern) = pattern else {
        return false;
    };
    let mut want: Vec<&str> = pattern.split_whitespace().collect();
    let Some(first) = want.first_mut() else {
        return false;
    };
    *first = shell::basename(first);
    want.len() <= c.words.len() && want.iter().zip(&c.words).all(|(w, have)| *w == have)
}

/// System folders a file tool must not write without asking.
fn is_system_path(path: &Path) -> bool {
    ["/etc", "/usr", "/boot", "/var/lib"]
        .iter()
        .any(|root| path.starts_with(root))
}

/// `path` made absolute against `cwd` and with `.` and `..` resolved by
/// text (no file system access). `None` for a relative path without `cwd`.
fn resolve(path: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd?.join(path)
    };
    if !joined.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn builtin() -> Vec<Rule> {
        [
            RuleKey::DeleteFolders,
            RuleKey::PushGit,
            RuleKey::SendMessages,
            RuleKey::SpendMoney,
            RuleKey::RunAsAdmin,
            RuleKey::InstallSoftware,
        ]
        .into_iter()
        .map(|key| Rule {
            key,
            enabled: true,
            pattern: None,
        })
        .collect()
    }

    fn bash(cmd: &str) -> ToolCall {
        ToolCall {
            tool: "Bash".into(),
            input: json!({ "command": cmd }),
            cwd: Some("/home/u/proj".into()),
        }
    }

    fn mcp(name: &str) -> ToolCall {
        ToolCall {
            tool: name.into(),
            input: json!({ "to": "a@b.c", "body": "hi" }),
            cwd: None,
        }
    }

    fn file(tool: &str, path: &str) -> ToolCall {
        ToolCall {
            tool: tool.into(),
            input: json!({ "file_path": path, "content": "x" }),
            cwd: Some("/home/u".into()),
        }
    }

    fn rule_of(call: &ToolCall) -> Option<RuleKey> {
        check(call, &builtin()).map(|m| m.rule)
    }

    fn assert_bash(rows: &[&str], want: Option<RuleKey>) {
        for row in rows {
            assert_eq!(rule_of(&bash(row)), want, "command: {row}");
        }
    }

    fn assert_mcp(rows: &[&str], want: Option<RuleKey>) {
        for row in rows {
            assert_eq!(rule_of(&mcp(row)), want, "tool: {row}");
        }
    }

    #[test]
    fn delete_folders_matches() {
        assert_bash(
            &[
                "rm -rf x",
                "rm -Rf x",
                "rm -fr x",
                "rm --recursive x",
                r#"rm -r "my folder""#,
                "cd a && rm -rf b",
                "rmdir x",
                "find . -name '*.tmp' -delete",
                r"find . -exec rm {} \;",
                "git clean -fdx",
                // Key order puts DeleteFolders before RunAsAdmin.
                "sudo rm -rf /tmp/x",
                "bash -c 'rm -rf x'",
                "nohup rm -r x &",
                "env A=1 rm -r x",
                "xargs rm -r",
                "timeout 10 rm -rf x",
                "timeout -s KILL --kill-after 5 1m rm -rf x",
                "setsid rm -r x",
                "ionice -c 3 rm -rf x",
                "chrt 50 rm -rf x",
                "pkexec rm -rf x",
            ],
            Some(RuleKey::DeleteFolders),
        );
    }

    #[test]
    fn delete_folders_passes() {
        assert_bash(
            &[
                "rm file.txt",
                "rm -f a b",
                "ls -r",
                "echo rm -rf x",
                // A `git` subcommand, not `rm`.
                "git rm -r --cached x",
            ],
            None,
        );
    }

    #[test]
    fn push_git_matches() {
        assert_bash(
            &[
                "git push",
                "git push --force origin main",
                "git -C repo push",
                "git -c x=y push",
                "git push --delete origin b",
                "gh repo delete x",
                "gh release create v1",
                "exec git push",
                "exec -a name git push",
                "stdbuf -oL git push",
                "stdbuf -o L git push",
            ],
            Some(RuleKey::PushGit),
        );
        assert_bash(&["git pull", "git status", "echo git push"], None);
    }

    #[test]
    fn send_messages_matches() {
        assert_bash(
            &["mail -s x a@b", "mailx a@b", "sendmail a@b", "mutt a@b"],
            Some(RuleKey::SendMessages),
        );
        assert_mcp(
            &[
                "mcp__gmail__send_email",
                "mcp__slack__post_message",
                "mcp__telegram__reply",
                "mcp__x__create_message",
            ],
            Some(RuleKey::SendMessages),
        );
        assert_mcp(&["mcp__gmail__search_threads"], None);
    }

    #[test]
    fn spend_money_matches() {
        assert_mcp(
            &[
                "mcp__stripe__create_charge",
                "mcp__stripe__refund",
                "mcp__stripe__create_payment_link",
                "mcp__mollie__create_payment",
            ],
            Some(RuleKey::SpendMoney),
        );
        assert_mcp(
            &[
                "mcp__plugin_revenuecat_RevenueCat__create-product",
                "mcp__stripe__list_customers",
            ],
            None,
        );
    }

    #[test]
    fn run_as_admin_matches() {
        assert_bash(
            &[
                "sudo ls",
                "sudo -E apt install x",
                "su -c x",
                "doas x",
                "pkexec x",
            ],
            Some(RuleKey::RunAsAdmin),
        );
        for (tool, path) in [
            ("Write", "/etc/hosts"),
            ("Edit", "/usr/local/bin/x"),
            ("Write", "/boot/grub/grub.cfg"),
            ("Edit", "/var/lib/x/y"),
        ] {
            assert_eq!(
                rule_of(&file(tool, path)),
                Some(RuleKey::RunAsAdmin),
                "{tool} {path}"
            );
        }
        assert_eq!(rule_of(&file("Write", "/home/u/etc/x")), None);
        assert_eq!(rule_of(&file("Write", "/var/log/x")), None);
    }

    #[test]
    fn install_software_matches() {
        assert_bash(
            &[
                "apt install x",
                "apt-get remove x",
                "dpkg -i x.deb",
                "snap install x",
                "flatpak install x",
                "brew install x",
                "brew upgrade",
                "npm i -g x",
                "npm install --global x",
                "pnpm add -g x",
                "yarn global add x",
                "pip install --user x",
                "cargo install x",
                "pipx install x",
                "pipx upgrade x",
                "python3 -m pip install --user x",
                "uv tool install x",
            ],
            Some(RuleKey::InstallSoftware),
        );
        // `pip install x` passes: the hook cannot see whether a virtual env
        // is active (spec §4.2).
        assert_bash(
            &[
                "npm install",
                "pnpm add x",
                "apt list",
                "pip install x",
                "python3 -m pip install x",
                "pipx list",
                "uv pip install x",
            ],
            None,
        );
    }

    #[test]
    fn custom_pattern_matches() {
        let rules = vec![Rule {
            key: RuleKey::Custom("r1".into()),
            enabled: true,
            pattern: Some("terraform apply".into()),
        }];
        for row in ["terraform apply -auto-approve", "cd x && terraform apply"] {
            let m = check(&bash(row), &rules).expect(row);
            assert_eq!(m.rule, RuleKey::Custom("r1".into()));
        }
        assert_eq!(check(&bash("terraform plan"), &rules), None);
    }

    #[test]
    fn disabled_rule_does_not_match() {
        let mut rules = builtin();
        for r in &mut rules {
            if r.key == RuleKey::PushGit {
                r.enabled = false;
            }
        }
        assert_eq!(check(&bash("git push"), &rules), None);
        assert_eq!(
            check(&bash("rm -rf x"), &rules).map(|m| m.rule),
            Some(RuleKey::DeleteFolders)
        );
    }

    #[test]
    fn first_matching_rule_wins_in_key_order() {
        let mut rules = builtin();
        rules.reverse();
        rules.insert(
            0,
            Rule {
                key: RuleKey::Custom("c".into()),
                enabled: true,
                pattern: Some("sudo".into()),
            },
        );
        let m = check(&bash("sudo rm -rf /tmp/x"), &rules).unwrap();
        assert_eq!(m.rule, RuleKey::DeleteFolders);
        assert_eq!(m.summary, "sudo rm -rf /tmp/x");
        let m = check(&bash("sudo apt install x"), &rules).unwrap();
        assert_eq!(m.rule, RuleKey::RunAsAdmin);
    }

    #[test]
    fn known_passes_are_documented() {
        // Spec §8 "Not a wall": the checker sees the command text, not its
        // intent. These get past every rule, on purpose and in writing.
        assert_bash(
            &[
                r#"python -c "import shutil; shutil.rmtree('x')""#,
                "sh ./cleanup.sh",
                "$CMD",
                r#"eval "$X""#,
            ],
            None,
        );
    }

    #[test]
    fn summaries() {
        let m = check(&file("Write", "/etc/hosts"), &builtin()).unwrap();
        assert_eq!(m.summary, "/etc/hosts");
        let m = check(&mcp("mcp__gmail__send_email"), &builtin()).unwrap();
        assert!(
            m.summary.starts_with("mcp__gmail__send_email "),
            "{}",
            m.summary
        );
        let long = format!("rm -rf {}", "x".repeat(800));
        let m = check(&bash(&long), &builtin()).unwrap();
        assert_eq!(m.summary.chars().count(), 500);
        assert!(m.summary.ends_with(" … (full command: 807 characters)"));
        // Only the matching command, single-spaced and re-quoted; nothing
        // left out, so no marker.
        let rows = [
            ("rm  -rf x", "rm -rf x"),
            (r#"rm -r "my folder""#, "rm -r 'my folder'"),
            ("bash -c 'git push'", "git push"),
            (r#"rm -r "it's" '' a\$b"#, r#"rm -r 'it'\''s' '' 'a$b'"#),
            (r"find . -exec rm {} \;", "find . -exec rm {} ';'"),
            (
                "cd a && git push",
                "git push … (full command: 16 characters)",
            ),
            (
                "bash -c 'cd a; git push'",
                "git push … (full command: 24 characters)",
            ),
        ];
        for (cmd, want) in rows {
            let m = check(&bash(cmd), &builtin()).unwrap();
            assert_eq!(m.summary, want, "command: {cmd}");
        }
        let m = check(&bash("ls && sudo  rm -rf x; rmdir y"), &builtin()).unwrap();
        assert_eq!(
            m.summary,
            "sudo rm -rf x; rmdir y … (full command: 29 characters)"
        );
    }

    #[test]
    fn summary_leads_with_the_matched_command() {
        let cmd = format!("echo {}; git push", "a".repeat(885));
        assert_eq!(cmd.chars().count(), 900);
        let m = check(&bash(&cmd), &builtin()).unwrap();
        assert_eq!(m.rule, RuleKey::PushGit);
        assert!(m.summary.starts_with("git push"), "{}", m.summary);
        assert!(
            m.summary.ends_with(" … (full command: 900 characters)"),
            "{}",
            m.summary
        );
        assert!(m.summary.chars().count() <= 500);
    }

    #[test]
    fn review_bypasses_are_closed() {
        assert_bash(
            &[
                "cat <<EOF\ndon't\nEOF\nrm -rf x",
                "echo 'abc; rm -rf x",
                "env -S 'rm -rf x'",
                "$'rm' -rf x",
                r"$'\u72m' -rf x",
                // An unterminated heredoc fails closed.
                "cat <<EOF\nrm -rf x",
                // `<<` in arithmetic is a shift, not a heredoc.
                "(( x = 1<<2 ))\nrm -rf x",
                // `$[ … ]` cannot hide a separator.
                r#"echo $[ "]" ]; rm -rf x"#,
                "echo $[\nrm -rf x",
            ],
            Some(RuleKey::DeleteFolders),
        );
        assert_bash(
            &[
                "bash -O extglob -c 'git push'",
                "bash --rcfile x -c 'git push'",
                "builtin exec git push",
                "echo $((1<<3)); git push",
                "echo $[1+2]; git push",
            ],
            Some(RuleKey::PushGit),
        );
        // A quoted heredoc body is data, not commands.
        // `E"O"F` is the quoted delimiter `EOF`, so that body is data too.
        assert_bash(
            &["cat <<'EOF'\nrm -rf x\nEOF", "cat <<E\"O\"F\nrm -rf x\nEOF"],
            None,
        );
    }

    #[test]
    fn file_tool_relative_path_uses_cwd() {
        let call = ToolCall {
            tool: "Edit".into(),
            input: json!({ "file_path": "../etc/passwd" }),
            cwd: Some("/usr".into()),
        };
        assert_eq!(rule_of(&call), Some(RuleKey::RunAsAdmin));
        let call = ToolCall {
            tool: "Write".into(),
            input: json!({ "file_path": "/home/u/../../etc/x" }),
            cwd: None,
        };
        assert_eq!(rule_of(&call), Some(RuleKey::RunAsAdmin));
    }

    #[test]
    fn rule_keys_round_trip() {
        let keys = [
            (
                RuleKey::DeleteFolders,
                "delete_folders",
                "Delete folders",
                "deletes a folder",
            ),
            (
                RuleKey::PushGit,
                "push_git",
                "Push to git",
                "pushes to a remote",
            ),
            (
                RuleKey::SendMessages,
                "send_messages",
                "Send messages or mail",
                "sends a message",
            ),
            (
                RuleKey::SpendMoney,
                "spend_money",
                "Spend money",
                "spends money",
            ),
            (
                RuleKey::RunAsAdmin,
                "run_as_admin",
                "Run as admin",
                "runs as admin",
            ),
            (
                RuleKey::InstallSoftware,
                "install_software",
                "Install or remove software",
                "installs or removes software",
            ),
        ];
        for (key, s, label, why) in keys {
            assert_eq!(key.as_str(), s);
            assert_eq!(RuleKey::parse(s), Some(key.clone()));
            assert_eq!(key.label(), label);
            assert_eq!(key.why(), why);
        }
        let c = RuleKey::Custom("01J".into());
        assert_eq!(c.as_str(), "custom:01J");
        assert_eq!(RuleKey::parse("custom:01J"), Some(c.clone()));
        assert_eq!(c.why(), "matches your rule");
        assert_eq!(RuleKey::parse("custom:"), None);
        assert_eq!(RuleKey::parse("nope"), None);
    }

    #[test]
    fn from_hook_json_reads_claude_input() {
        let v = json!({
            "session_id": "s", "transcript_path": "/t", "cwd": "/abs/dir",
            "prompt_id": "p", "hook_event_name": "PreToolUse",
            "tool_name": "Bash", "tool_input": { "command": "touch x" }
        });
        let call = ToolCall::from_hook_json(&v).unwrap();
        assert_eq!(call.tool, "Bash");
        assert_eq!(call.input, json!({ "command": "touch x" }));
        assert_eq!(call.cwd, Some(PathBuf::from("/abs/dir")));
        assert_eq!(ToolCall::from_hook_json(&json!({ "cwd": "/x" })), None);
    }

    #[test]
    fn input_hash_ignores_whitespace_runs() {
        let a = input_hash(&bash("git  push"));
        let b = input_hash(&bash("git push"));
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, input_hash(&bash("git pull")));
    }

    #[test]
    fn input_hash_differs_by_tool() {
        let a = ToolCall {
            tool: "Bash".into(),
            input: json!({ "command": "x" }),
            cwd: None,
        };
        let b = ToolCall {
            tool: "mcp__s__run".into(),
            ..a.clone()
        };
        assert_ne!(input_hash(&a), input_hash(&b));
    }

    #[test]
    fn input_hash_ignores_key_order() {
        let a = ToolCall {
            tool: "T".into(),
            input: serde_json::from_str(r#"{"a":1,"b":"x"}"#).unwrap(),
            cwd: None,
        };
        let b = ToolCall {
            input: serde_json::from_str(r#"{"b":"x","a":1}"#).unwrap(),
            ..a.clone()
        };
        assert_eq!(input_hash(&a), input_hash(&b));
    }
}
