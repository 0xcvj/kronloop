//! A small shell splitter for the ask-first matcher (spec §4.2).
//!
//! Best effort, by design (spec §11): single and double quotes, backslash
//! escapes, the separators `;` `&&` `||` `|` `&` newline and `(` `)`,
//! `$(…)` and backticks read as their own commands, `#` comments, and
//! `bash|sh|zsh -c '<literal>'` read one level deep. Not handled: heredoc
//! bodies (their lines are read as commands, which asks more, never less),
//! variables, aliases, functions, `eval` and scripts (spec §8).

/// Words of each simple command in `cmd`, in order. Commands found inside
/// `$(…)` or backticks follow the command that holds them; a
/// `bash|sh|zsh -c '<literal>'` command is replaced by the commands of the
/// literal, each keeping the words in front of the shell (`sudo`, `env A=1`).
pub fn simple_commands(cmd: &str) -> Vec<Vec<String>> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut out = Vec::new();
    for words in split(&chars) {
        match shell_literal(&words) {
            Some((shell_at, literal)) => {
                let inner: Vec<char> = literal.chars().collect();
                for inner_words in split(&inner) {
                    let mut w = words[..shell_at].to_vec();
                    w.extend(inner_words);
                    out.push(w);
                }
            }
            None => out.push(words),
        }
    }
    out
}

/// Where the command word of a simple command is, past leading
/// `VAR=value` words, shell grammar words (`if`, `then`, `!`, `{`, …) and
/// the prefixes `env nice nohup time command xargs sudo doas pkexec timeout
/// exec stdbuf ionice setsid chrt` with their options and values. The flag
/// is true when a `sudo`, `doas` or `pkexec` prefix was skipped.
pub(crate) fn command_start(words: &[String]) -> (usize, bool) {
    let mut i = 0;
    let mut admin = false;
    while i < words.len() {
        let w = words[i].as_str();
        if is_assignment(w) || GRAMMAR.contains(&w) {
            i += 1;
            continue;
        }
        let name = basename(w);
        let Some((arg_opts, positionals)) = prefix_arg_options(name) else {
            break;
        };
        admin |= matches!(name, "sudo" | "doas" | "pkexec");
        i += 1;
        while i < words.len() {
            let o = words[i].as_str();
            if o == "--" {
                i += 1;
                break;
            }
            if !o.starts_with('-') {
                break;
            }
            i += 1;
            if arg_opts.contains(&o) {
                i += 1;
            }
        }
        // `timeout 10 …`, `chrt 50 …`: the prefix's own value words.
        i += positionals;
    }
    (i.min(words.len()), admin)
}

/// The last path part of a command word: `/usr/bin/rm` reads as `rm`.
pub(crate) fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

const GRAMMAR: &[&str] = &[
    "!", "{", "}", "if", "then", "else", "elif", "do", "while", "until",
];

/// Prefix commands that run the next word: the options of each that take
/// a separate value, and how many value words follow the options
/// (`timeout <duration>`, `chrt <priority>`).
fn prefix_arg_options(name: &str) -> Option<(&'static [&'static str], usize)> {
    let opts: &'static [&'static str] = match name {
        "env" => &["-u", "-C", "-S"],
        "nice" => &["-n"],
        "nohup" | "command" | "setsid" => &[],
        "time" => &["-f", "-o"],
        "xargs" => &["-a", "-d", "-E", "-I", "-L", "-n", "-P", "-s"],
        "sudo" => &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U", "-T"],
        "doas" => &["-u", "-C"],
        "pkexec" => &["--user"],
        "timeout" => &["-s", "--signal", "-k", "--kill-after"],
        "exec" => &["-a"],
        "stdbuf" => &["-i", "-o", "-e", "--input", "--output", "--error"],
        "ionice" => &["-c", "-n", "--class", "--classdata"],
        "chrt" => &[],
        _ => return None,
    };
    let positionals = usize::from(matches!(name, "timeout" | "chrt"));
    Some((opts, positionals))
}

fn is_assignment(w: &str) -> bool {
    let Some((name, _)) = w.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// For `[prefixes…] bash|sh|zsh [options] -c '<literal>' …`: the index of
/// the shell word and the literal.
fn shell_literal(words: &[String]) -> Option<(usize, &str)> {
    let (at, _) = command_start(words);
    let shell = words.get(at)?;
    if !matches!(basename(shell), "bash" | "sh" | "zsh") {
        return None;
    }
    let mut j = at + 1;
    while let Some(w) = words.get(j) {
        if w == "-o" || w == "+o" {
            j += 2;
            continue;
        }
        let is_short = w.len() > 1 && (w.starts_with('-') || w.starts_with('+'));
        if !is_short {
            return None;
        }
        if !w.starts_with("--") && w[1..].contains('c') {
            return words.get(j + 1).map(|l| (at, l.as_str()));
        }
        j += 1;
    }
    None
}

/// Splits into simple commands; the words of `$(…)` and backtick commands
/// come after the command that holds them.
fn split(s: &[char]) -> Vec<Vec<String>> {
    let mut sp = Splitter::default();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let next = s.get(i + 1).copied();
        match c {
            ' ' | '\t' | '\r' => {
                sp.end_word();
                i += 1;
            }
            '\n' | ';' | '(' | ')' => {
                sp.end_command();
                i += 1;
            }
            '|' => {
                sp.end_command();
                i += 1;
                if matches!(s.get(i), Some('|') | Some('&')) {
                    i += 1;
                }
            }
            '&' => {
                let in_redirect = sp
                    .word
                    .as_deref()
                    .is_some_and(|w| w.ends_with('>') || w.ends_with('<'));
                if in_redirect || next == Some('>') {
                    sp.push('&');
                    i += 1;
                } else {
                    sp.end_command();
                    i += 1;
                    if s.get(i) == Some(&'&') {
                        i += 1;
                    }
                }
            }
            '#' if sp.word.is_none() => {
                while i < s.len() && s[i] != '\n' {
                    i += 1;
                }
            }
            '\\' => match next {
                Some('\n') => i += 2,
                Some(n) => {
                    sp.push(n);
                    i += 2;
                }
                None => i += 1,
            },
            '\'' => {
                sp.word.get_or_insert_with(String::new);
                i += 1;
                while i < s.len() && s[i] != '\'' {
                    sp.push(s[i]);
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                sp.word.get_or_insert_with(String::new);
                i += 1;
                while i < s.len() && s[i] != '"' {
                    let n = s.get(i + 1).copied();
                    match s[i] {
                        '\\' if matches!(n, Some('$' | '`' | '"' | '\\')) => {
                            sp.push(n.unwrap_or('\\'));
                            i += 2;
                        }
                        '\\' if n == Some('\n') => i += 2,
                        '$' if n == Some('(') => i = sp.substitution(s, i),
                        '`' => i = sp.substitution(s, i),
                        ch => {
                            sp.push(ch);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            '$' if next == Some('(') => i = sp.substitution(s, i),
            '`' => i = sp.substitution(s, i),
            ch => {
                sp.push(ch);
                i += 1;
            }
        }
    }
    sp.end_command();
    sp.out
}

#[derive(Default)]
struct Splitter {
    out: Vec<Vec<String>>,
    /// Commands found in substitutions of the current command.
    subs: Vec<Vec<String>>,
    words: Vec<String>,
    /// `Some` once a word has started, so `""` still counts as a word.
    word: Option<String>,
}

impl Splitter {
    fn push(&mut self, c: char) {
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn end_word(&mut self) {
        if let Some(w) = self.word.take() {
            self.words.push(w);
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        if !self.words.is_empty() {
            self.out.push(std::mem::take(&mut self.words));
        }
        self.out.append(&mut self.subs);
    }

    /// Reads a `$(…)` (at `$`) or backtick (at `` ` ``) substitution that
    /// starts at `i`: its commands go to `subs`, its text stays in the
    /// current word. Returns the index just past it.
    fn substitution(&mut self, s: &[char], i: usize) -> usize {
        let (body_start, body_end, after) = if s[i] == '`' {
            let mut j = i + 1;
            while j < s.len() && s[j] != '`' {
                j += if s[j] == '\\' { 2 } else { 1 };
            }
            let end = j.min(s.len());
            (i + 1, end, (end + 1).min(s.len()))
        } else {
            let end = matching_paren(s, i + 2);
            (i + 2, end, (end + 1).min(s.len()))
        };
        self.subs.extend(split(&s[body_start..body_end]));
        for &c in &s[i..after] {
            self.push(c);
        }
        after
    }
}

/// Index of the `)` closing a `$(` whose body starts at `from` (or the end
/// of input when it is not closed). Quotes inside the body are respected.
fn matching_paren(s: &[char], from: usize) -> usize {
    let mut depth = 0usize;
    let mut j = from;
    let mut single = false;
    let mut double = false;
    while j < s.len() {
        let c = s[j];
        match c {
            '\\' if !single => j += 1,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                if depth == 0 {
                    return j;
                }
                depth -= 1;
            }
            _ => {}
        }
        j += 1;
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(s: &str) -> Vec<Vec<&'static str>> {
        // Leak for terse comparisons in tests only.
        simple_commands(s)
            .into_iter()
            .map(|c| {
                c.into_iter()
                    .map(|w| &*Box::leak(w.into_boxed_str()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn splits_on_separators() {
        assert_eq!(
            cmds("a 1; b 2 && c || d | e & f\ng"),
            vec![
                vec!["a", "1"],
                vec!["b", "2"],
                vec!["c"],
                vec!["d"],
                vec!["e"],
                vec!["f"],
                vec!["g"]
            ]
        );
    }

    #[test]
    fn quotes_and_escapes() {
        assert_eq!(
            cmds(r#"rm -r "my folder" 'it''s' a\ b"#),
            vec![vec!["rm", "-r", "my folder", "its", "a b"]]
        );
        assert_eq!(
            cmds(r"find . -exec rm {} \;"),
            vec![vec!["find", ".", "-exec", "rm", "{}", ";"]]
        );
        assert_eq!(
            cmds(r#"echo "a \"b\" c""#),
            vec![vec!["echo", r#"a "b" c"#]]
        );
    }

    #[test]
    fn redirections_do_not_split() {
        assert_eq!(
            cmds("rm -rf x >/dev/null 2>&1 &"),
            vec![vec!["rm", "-rf", "x", ">/dev/null", "2>&1"]]
        );
    }

    #[test]
    fn substitutions_are_their_own_commands() {
        let got = cmds("echo $(rm -rf x) `git push`");
        assert!(got.contains(&vec!["rm", "-rf", "x"]), "{got:?}");
        assert!(got.contains(&vec!["git", "push"]), "{got:?}");
        assert_eq!(got[0][0], "echo");
        let got = cmds(r#"echo "now $(sudo ls)""#);
        assert!(got.contains(&vec!["sudo", "ls"]), "{got:?}");
        // Single quotes are literal.
        assert_eq!(
            cmds("echo '$(rm -rf x)'"),
            vec![vec!["echo", "$(rm -rf x)"]]
        );
    }

    #[test]
    fn subshells_split() {
        assert_eq!(
            cmds("(cd a && rm -rf b)"),
            vec![vec!["cd", "a"], vec!["rm", "-rf", "b"]]
        );
    }

    #[test]
    fn shell_dash_c_is_read_one_level() {
        assert_eq!(
            cmds("bash -c 'cd a; git push'"),
            vec![vec!["cd", "a"], vec!["git", "push"]]
        );
        assert_eq!(cmds("sh -lc \"rm -rf x\""), vec![vec!["rm", "-rf", "x"]]);
        // Prefix words in front of the shell are kept on each inner command.
        assert_eq!(
            cmds("sudo bash -c 'ls; rm -rf x'"),
            vec![vec!["sudo", "ls"], vec!["sudo", "rm", "-rf", "x"]]
        );
        // One level only.
        assert_eq!(
            cmds(r#"bash -c "sh -c 'git push'""#),
            vec![vec!["sh", "-c", "git push"]]
        );
        // A script file is not read.
        assert_eq!(cmds("sh ./cleanup.sh"), vec![vec!["sh", "./cleanup.sh"]]);
    }

    #[test]
    fn comments_and_continuations() {
        assert_eq!(cmds("ls # rm -rf x"), vec![vec!["ls"]]);
        assert_eq!(cmds("rm \\\n -rf x"), vec![vec!["rm", "-rf", "x"]]);
    }

    #[test]
    fn empty_input_gives_nothing() {
        assert!(simple_commands("").is_empty());
        assert!(simple_commands(" ; && ").is_empty());
    }
}
