//! A small shell splitter for the ask-first matcher (spec §4.2).
//!
//! Best effort, by design (spec §11): single and double quotes, `$'…'`,
//! backslash escapes, the separators `;` `&&` `||` `|` `&` newline and
//! `(` `)`, `$(…)` and backticks read as their own commands, `#` comments,
//! `bash|sh|zsh -c '<literal>'` and `env -S '<line>'` read one level deep.
//!
//! Heredoc bodies (`<<WORD`, `<<-WORD`, `<<'WORD'`, `<<"WORD"`,
//! `<<E"O"F`) are data: their lines are skipped up to the terminator line,
//! so `rm -rf x` inside one does not ask. When the delimiter is not quoted,
//! the `$(…)` and backtick commands in the body are still read, as the
//! shell runs them. `<<` inside `((…))`, `$((…))` and `$[…]` is a shift,
//! not a heredoc.
//!
//! Fails closed on broken input: a quote that is never closed is ignored
//! and the rest is read as unquoted text; a heredoc whose terminator line
//! never comes is not data, its lines are read as commands. Neither can
//! hide the commands after it. Not handled: variables, aliases, functions, `eval` and
//! scripts (spec §8).

/// Words of each simple command in `cmd`, in order. Commands found inside
/// `$(…)` or backticks follow the command that holds them; a
/// `bash|sh|zsh -c '<literal>'` command is replaced by the commands of the
/// literal, each keeping the words in front of the shell (`sudo`, `env A=1`),
/// and `env -S '<line>'` is replaced by the commands of the line.
pub fn simple_commands(cmd: &str) -> Vec<Vec<String>> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut out = Vec::new();
    for words in split(&chars) {
        for words in expand_split_string(words) {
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
    }
    out
}

/// Where a simple command's command word is (see [`command_start`]).
pub(crate) struct Start {
    /// Index of the command word (`words.len()` when there is none).
    pub at: usize,
    /// A `sudo`, `doas` or `pkexec` prefix was skipped.
    pub admin: bool,
    /// An `env -S <line>` option: the index of the option word, the index
    /// of the word holding the line (the same word for `-S<line>` and
    /// `--split-string=<line>`), and the line.
    split_string: Option<(usize, usize, String)>,
}

/// Where the command word of a simple command is, past leading
/// `VAR=value` words, shell grammar words (`if`, `then`, `!`, `{`, …) and
/// the prefixes `env nice nohup time command builtin xargs sudo doas pkexec
/// timeout exec stdbuf ionice setsid chrt` with their options and values.
pub(crate) fn command_start(words: &[String]) -> Start {
    let mut i = 0;
    let mut admin = false;
    let mut split_string = None;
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
            if name == "env" && split_string.is_none() {
                if o == "-S" || o == "--split-string" {
                    if let Some(line) = words.get(i + 1) {
                        split_string = Some((i, i + 1, line.clone()));
                    }
                } else if let Some(line) = o
                    .strip_prefix("--split-string=")
                    .or_else(|| o.strip_prefix("-S"))
                {
                    split_string = Some((i, i, line.to_string()));
                }
            }
            i += 1;
            if arg_opts.contains(&o) {
                i += 1;
            }
        }
        // `timeout 10 …`, `chrt 50 …`: the prefix's own value words.
        i += positionals;
    }
    Start {
        at: i.min(words.len()),
        admin,
        split_string,
    }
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
        "env" => &["-u", "-C", "-S", "--unset", "--chdir", "--split-string"],
        "nice" => &["-n"],
        "nohup" | "command" | "builtin" | "setsid" => &[],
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

/// `env [opts] -S '<line>' [args]` becomes the commands of `<line>`, each
/// keeping the words before the option; trailing args go on the last one.
fn expand_split_string(words: Vec<String>) -> Vec<Vec<String>> {
    let Some((first, last, line)) = command_start(&words).split_string else {
        return vec![words];
    };
    let inner_chars: Vec<char> = line.chars().collect();
    let mut inner = split(&inner_chars);
    if inner.is_empty() {
        inner.push(Vec::new());
    }
    let n = inner.len();
    inner
        .into_iter()
        .enumerate()
        .map(|(k, inner_words)| {
            let mut w = words[..first].to_vec();
            w.extend(inner_words);
            if k + 1 == n {
                w.extend(words[last + 1..].iter().cloned());
            }
            w
        })
        .collect()
}

/// For `[prefixes…] bash|sh|zsh [options] -c '<literal>' …`: the index of
/// the shell word and the literal.
fn shell_literal(words: &[String]) -> Option<(usize, &str)> {
    let at = command_start(words).at;
    let shell = words.get(at)?;
    if !matches!(basename(shell), "bash" | "sh" | "zsh") {
        return None;
    }
    let mut j = at + 1;
    while let Some(w) = words.get(j) {
        if matches!(
            w.as_str(),
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
        ) {
            j += 2;
            continue;
        }
        let is_option = w.len() > 1 && (w.starts_with('-') || w.starts_with('+'));
        if !is_option {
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
    split_with(s, true)
}

/// [`split`], with `<<` read as a heredoc only when `heredocs` is true
/// (false inside arithmetic, where it is a shift).
fn split_with(s: &[char], heredocs_on: bool) -> Vec<Vec<String>> {
    let mut sp = Splitter::default();
    let mut heredocs: Vec<Heredoc> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let next = s.get(i + 1).copied();
        match c {
            ' ' | '\t' | '\r' => {
                sp.end_word();
                i += 1;
            }
            '\n' => {
                sp.end_command();
                i += 1;
                if !heredocs.is_empty() {
                    let mut bodies = Vec::new();
                    i = skip_heredoc_bodies(s, i, &heredocs, &mut bodies);
                    heredocs.clear();
                    for (from, to) in bodies {
                        sp.out.extend(body_substitutions(&s[..to], from));
                    }
                }
            }
            '(' if next == Some('(') => {
                // `(( … ))` arithmetic. Bash may also read it as nested
                // subshells, so its body is still read as commands.
                sp.end_command();
                let end = matching_paren(s, i + 1, true);
                sp.out.extend(split_with(&s[i + 2..end.max(i + 2)], false));
                i = (end + 1).min(s.len());
            }
            ';' | '(' | ')' => {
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
            '<' if next == Some('<') && heredocs_on => match heredoc_op(s, i) {
                Some((doc, after)) => {
                    sp.end_word();
                    for &ch in &s[i..after] {
                        sp.push(ch);
                    }
                    sp.end_word();
                    heredocs.push(doc);
                    i = after;
                }
                None => {
                    // `<<<` here-string: an ordinary word.
                    while s.get(i) == Some(&'<') {
                        sp.push('<');
                        i += 1;
                    }
                }
            },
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
            '\'' => match s[i + 1..].iter().position(|&ch| ch == '\'') {
                Some(len) => {
                    sp.word.get_or_insert_with(String::new);
                    for &ch in &s[i + 1..i + 1 + len] {
                        sp.push(ch);
                    }
                    i += len + 2;
                }
                // Never closed: read the rest as unquoted text.
                None => i += 1,
            },
            '"' => {
                if double_quote_end(s, i).is_none() {
                    // Never closed: read the rest as unquoted text.
                    i += 1;
                    continue;
                }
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
            '$' if next == Some('\'') => match ansi_c_quote(s, i) {
                Some((text, after)) => {
                    sp.word.get_or_insert_with(String::new);
                    for ch in text.chars() {
                        sp.push(ch);
                    }
                    i = after;
                }
                // Never closed: read the rest as unquoted text.
                None => i += 2,
            },
            '$' if next == Some('[') => match bracket_end(s, i + 2) {
                // `$[ … ]` arithmetic. Its body is still read as commands
                // (like `((`), so nothing in it can hide a separator.
                Some(end) => {
                    sp.subs.extend(split_with(&s[i + 2..end], false));
                    for &ch in &s[i..=end] {
                        sp.push(ch);
                    }
                    i = end + 1;
                }
                // Never closed: ordinary text, the rest is read normally.
                None => {
                    sp.push('$');
                    i += 1;
                }
            },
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

/// Index of the `]` closing a `$[` whose body starts at `from`, stepping
/// over quotes, backslash escapes, `$(…)` and backticks. `None` when it is
/// never closed (or something inside it is not).
fn bracket_end(s: &[char], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = from;
    while j < s.len() {
        match s[j] {
            '\\' => j += 2,
            '\'' => j += s[j + 1..].iter().position(|&c| c == '\'')? + 2,
            '"' => j = double_quote_end(s, j)? + 1,
            '$' if s.get(j + 1) == Some(&'(') => {
                let end = matching_paren(s, j + 2, s.get(j + 2) == Some(&'('));
                if end >= s.len() {
                    return None;
                }
                j = end + 1;
            }
            '`' => {
                let end = backtick_end(s, j + 1);
                if end >= s.len() {
                    return None;
                }
                j = end + 1;
            }
            '[' => {
                depth += 1;
                j += 1;
            }
            ']' if depth == 0 => return Some(j),
            ']' => {
                depth -= 1;
                j += 1;
            }
            _ => j += 1,
        }
    }
    None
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
        let arithmetic = s[i] == '$' && s.get(i + 2) == Some(&'(');
        let (body_start, body_end) = if s[i] == '`' {
            (i + 1, backtick_end(s, i + 1))
        } else {
            (i + 2, matching_paren(s, i + 2, arithmetic))
        };
        let after = (body_end + 1).min(s.len());
        // `$(( … ))`: `<<` is a shift; the body is still read as commands
        // (bash may read `$((…))` as a nested subshell).
        self.subs
            .extend(split_with(&s[body_start..body_end], !arithmetic));
        for &c in &s[i..after] {
            self.push(c);
        }
        after
    }
}

/// Index of the backtick closing one whose body starts at `from` (or the
/// end of input).
fn backtick_end(s: &[char], from: usize) -> usize {
    let mut j = from;
    while j < s.len() && s[j] != '`' {
        j += if s[j] == '\\' { 2 } else { 1 };
    }
    j.min(s.len())
}

/// Index of the `"` closing the one at `i`, or `None` when it is never
/// closed. Mirrors how `split` reads a double-quoted word.
fn double_quote_end(s: &[char], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < s.len() {
        match s[j] {
            '"' => return Some(j),
            '\\' => j += 2,
            '$' if s.get(j + 1) == Some(&'(') => {
                let end = matching_paren(s, j + 2, s.get(j + 2) == Some(&'('));
                if end >= s.len() {
                    return None;
                }
                j = end + 1;
            }
            '`' => {
                let end = backtick_end(s, j + 1);
                if end >= s.len() {
                    return None;
                }
                j = end + 1;
            }
            _ => j += 1,
        }
    }
    None
}

/// Decodes a `$'…'` word starting at `i` (the `$`): its text and the index
/// just past the closing quote, or `None` when it is never closed.
fn ansi_c_quote(s: &[char], i: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut j = i + 2;
    loop {
        match *s.get(j)? {
            '\'' => return Some((out, j + 1)),
            '\\' => {
                let n = *s.get(j + 1)?;
                j += 2;
                match n {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'a' => out.push('\x07'),
                    'b' => out.push('\x08'),
                    'e' | 'E' => out.push('\x1b'),
                    'f' => out.push('\x0c'),
                    'v' => out.push('\x0b'),
                    '\\' | '\'' | '"' | '?' => out.push(n),
                    'x' => {
                        let digits: String = s[j..]
                            .iter()
                            .take(2)
                            .take_while(|c| c.is_ascii_hexdigit())
                            .collect();
                        j += digits.len();
                        match u32::from_str_radix(&digits, 16)
                            .ok()
                            .and_then(char::from_u32)
                        {
                            Some(ch) => out.push(ch),
                            None => out.push_str("\\x"),
                        }
                    }
                    'u' | 'U' => {
                        let max = if n == 'u' { 4 } else { 8 };
                        let digits: String = s[j..]
                            .iter()
                            .take(max)
                            .take_while(|c| c.is_ascii_hexdigit())
                            .collect();
                        j += digits.len();
                        match u32::from_str_radix(&digits, 16)
                            .ok()
                            .and_then(char::from_u32)
                        {
                            Some(ch) => out.push(ch),
                            None => {
                                out.push('\\');
                                out.push(n);
                            }
                        }
                    }
                    'c' => match s.get(j) {
                        // Control character: `\cA` is 0x01, `\c?` is DEL.
                        Some(&x) => {
                            j += 1;
                            let code = if x == '?' {
                                0x7f
                            } else {
                                u32::from(x.to_ascii_uppercase()) & 0x1f
                            };
                            out.extend(char::from_u32(code));
                        }
                        None => out.push_str("\\c"),
                    },
                    '0'..='7' => {
                        let mut digits: String = n.to_string();
                        digits.extend(s[j..].iter().take(2).take_while(|c| matches!(c, '0'..='7')));
                        j += digits.len() - 1;
                        if let Some(ch) = u32::from_str_radix(&digits, 8)
                            .ok()
                            .and_then(char::from_u32)
                        {
                            out.push(ch);
                        }
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
}

/// A heredoc waiting for its body after the end of the current line.
struct Heredoc {
    delimiter: String,
    /// `<<-`: leading tabs are stripped from body lines.
    strip_tabs: bool,
    /// The delimiter was quoted, so the body is not expanded.
    quoted: bool,
}

/// Reads a heredoc operator at `i` (the first `<` of `<<`): the heredoc
/// and the index just past its delimiter word. `None` for `<<<` or a
/// missing delimiter.
fn heredoc_op(s: &[char], i: usize) -> Option<(Heredoc, usize)> {
    if s.get(i + 1) != Some(&'<') || s.get(i + 2) == Some(&'<') {
        return None;
    }
    let mut j = i + 2;
    let strip_tabs = s.get(j) == Some(&'-');
    if strip_tabs {
        j += 1;
    }
    while matches!(s.get(j), Some(' ' | '\t')) {
        j += 1;
    }
    let mut delimiter = String::new();
    let mut quoted = false;
    while let Some(&c) = s.get(j) {
        match c {
            '\'' | '"' => {
                quoted = true;
                j += 1;
                while let Some(&d) = s.get(j) {
                    if d == c {
                        break;
                    }
                    delimiter.push(d);
                    j += 1;
                }
                j += 1;
            }
            '\\' => {
                quoted = true;
                if let Some(&d) = s.get(j + 1) {
                    delimiter.push(d);
                }
                j += 2;
            }
            c if c.is_whitespace() || ";|&<>()".contains(c) => break,
            c => {
                delimiter.push(c);
                j += 1;
            }
        }
    }
    if delimiter.is_empty() {
        return None;
    }
    let doc = Heredoc {
        delimiter,
        strip_tabs,
        quoted,
    };
    Some((doc, j.min(s.len())))
}

/// Skips the bodies of `docs`, in order, from the line starting at `i`.
/// Pushes the `(start, end)` of each body whose delimiter was not quoted
/// to `bodies`. Returns the index after the last terminator line. A body
/// whose terminator line never comes fails closed: the index of its first
/// line is returned, so the rest is read as commands.
fn skip_heredoc_bodies(
    s: &[char],
    mut i: usize,
    docs: &[Heredoc],
    bodies: &mut Vec<(usize, usize)>,
) -> usize {
    for doc in docs {
        let start = i;
        loop {
            if i >= s.len() {
                return start.min(s.len());
            }
            let line_end = s[i..]
                .iter()
                .position(|&c| c == '\n')
                .map_or(s.len(), |p| i + p);
            let mut line = &s[i..line_end];
            if doc.strip_tabs {
                while line.first() == Some(&'\t') {
                    line = &line[1..];
                }
            }
            if line.last() == Some(&'\r') {
                line = &line[..line.len() - 1];
            }
            if line.iter().copied().eq(doc.delimiter.chars()) {
                if !doc.quoted {
                    bodies.push((start, i));
                }
                i = line_end + 1;
                break;
            }
            i = line_end + 1;
        }
    }
    i.min(s.len())
}

/// The commands of the `$(…)` and backtick substitutions in an unquoted
/// heredoc body `s[from..]`: the shell runs those.
fn body_substitutions(s: &[char], from: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut j = from;
    while j < s.len() {
        match s[j] {
            '\\' => j += 2,
            '$' if s.get(j + 1) == Some(&'(') => {
                let arithmetic = s.get(j + 2) == Some(&'(');
                let end = matching_paren(s, j + 2, arithmetic);
                out.extend(split_with(&s[j + 2..end], !arithmetic));
                j = end + 1;
            }
            '`' => {
                let end = backtick_end(s, j + 1);
                out.extend(split(&s[j + 1..end]));
                j = end + 1;
            }
            _ => j += 1,
        }
    }
    out
}

/// Index of the `)` closing a `$(` whose body starts at `from` (or the end
/// of input when it is not closed). Quotes and heredoc bodies inside the
/// body are respected; inside arithmetic (`arithmetic` for a `$((` body,
/// and any `((` met on the way) `<<` is a shift.
fn matching_paren(s: &[char], from: usize, arithmetic: bool) -> usize {
    // Arithmetic lasts until the depth falls back to this value.
    let mut arith_until: Option<usize> = arithmetic.then_some(0);
    let mut depth = 0usize;
    let mut j = from;
    let mut single = false;
    let mut double = false;
    let mut heredocs: Vec<Heredoc> = Vec::new();
    while j < s.len() {
        let c = s[j];
        let quoted = single || double;
        match c {
            '\\' if !single => j += 1,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '<' if !quoted && arith_until.is_none() => {
                if let Some((doc, after)) = heredoc_op(s, j) {
                    heredocs.push(doc);
                    j = after;
                    continue;
                }
            }
            '\n' if !quoted && !heredocs.is_empty() => {
                j = skip_heredoc_bodies(s, j + 1, &heredocs, &mut Vec::new());
                heredocs.clear();
                continue;
            }
            '(' if !quoted => {
                if arith_until.is_none() && s.get(j + 1) == Some(&'(') {
                    arith_until = Some(depth);
                }
                depth += 1;
            }
            ')' if !quoted => {
                if depth == 0 {
                    return j;
                }
                depth -= 1;
                if arith_until == Some(depth) {
                    arith_until = None;
                }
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
    fn heredoc_bodies_are_data() {
        // A quote inside the body must not swallow the commands after it.
        assert_eq!(
            cmds("cat <<EOF\ndon't\nEOF\nrm -rf x"),
            vec![vec!["cat", "<<EOF"], vec!["rm", "-rf", "x"]]
        );
        assert_eq!(
            cmds("cat <<'EOF'\nrm -rf x\nEOF"),
            vec![vec!["cat", "<<'EOF'"]]
        );
        assert_eq!(
            cmds("cat <<-\"END\" > f\n\trm -rf x\n\tEND\ngit push"),
            vec![vec!["cat", "<<-\"END\"", ">", "f"], vec!["git", "push"]]
        );
        // An unquoted body still runs its substitutions.
        assert_eq!(
            cmds("cat <<EOF\n$(git push)\nEOF"),
            vec![vec!["cat", "<<EOF"], vec!["git", "push"]]
        );
        // Inside a substitution body too.
        let got = cmds("x=$(cat <<EOF\nit's\nEOF\n); rm -rf y");
        assert!(got.contains(&vec!["rm", "-rf", "y"]), "{got:?}");
        assert!(got.contains(&vec!["cat", "<<EOF"]), "{got:?}");
        // A here-string is not a heredoc.
        assert_eq!(
            cmds("cat <<< hi; ls"),
            vec![vec!["cat", "<<<", "hi"], vec!["ls"]]
        );
    }

    #[test]
    fn unterminated_heredoc_fails_closed() {
        assert_eq!(
            cmds("cat <<EOF\nrm -rf x"),
            vec![vec!["cat", "<<EOF"], vec!["rm", "-rf", "x"]]
        );
        // `E"O"F` is the delimiter `EOF` (quoted): the body is data.
        assert_eq!(
            cmds("cat <<E\"O\"F\nrm -rf x\nEOF"),
            vec![vec!["cat", "<<E\"O\"F"]]
        );
    }

    #[test]
    fn no_heredoc_inside_arithmetic() {
        let got = cmds("(( x = 1<<2 ))\nrm -rf x");
        assert!(got.contains(&vec!["rm", "-rf", "x"]), "{got:?}");
        let got = cmds("echo $((1<<3)); git push");
        assert!(got.contains(&vec!["git", "push"]), "{got:?}");
        let got = cmds("echo $[1<<3]\ngit push");
        assert!(got.contains(&vec!["git", "push"]), "{got:?}");
        // `$[ … ]` cannot hide a separator.
        for (cmd, want) in [
            (r#"echo $[ "]" ]; rm -rf x"#, vec!["rm", "-rf", "x"]),
            ("echo $[1+2]; git push", vec!["git", "push"]),
            ("echo $[1\nrm -rf x", vec!["rm", "-rf", "x"]),
            ("echo $[1; rm -rf x]", vec!["rm", "-rf", "x"]),
            ("echo $[ $(echo ]) ] && git push", vec!["git", "push"]),
        ] {
            let got = cmds(cmd);
            assert!(got.contains(&want), "{cmd}: {got:?}");
        }
        let got = cmds("x=$(echo $((1<<2))\nrm -rf y)");
        assert!(got.contains(&vec!["rm", "-rf", "y"]), "{got:?}");
    }

    #[test]
    fn unclosed_quotes_fail_closed() {
        assert_eq!(
            cmds("echo 'abc; rm -rf x"),
            vec![vec!["echo", "abc"], vec!["rm", "-rf", "x"]]
        );
        assert_eq!(
            cmds("echo \"abc; git push"),
            vec![vec!["echo", "abc"], vec!["git", "push"]]
        );
    }

    #[test]
    fn ansi_c_quotes_are_decoded() {
        assert_eq!(cmds("$'rm' -rf x"), vec![vec!["rm", "-rf", "x"]]);
        assert_eq!(
            cmds(r"echo $'a\tb\n\\\'\x41'"),
            vec![vec!["echo", "a\tb\n\\'A"]]
        );
        assert_eq!(cmds(r"$'\x72m' -r x"), vec![vec!["rm", "-r", "x"]]);
        assert_eq!(cmds(r"$'\u72m' -r x"), vec![vec!["rm", "-r", "x"]]);
        assert_eq!(cmds(r"$'\U00000072m' -r x"), vec![vec!["rm", "-r", "x"]]);
        assert_eq!(
            cmds(r"echo $'\cA\c?\ca'"),
            vec![vec!["echo", "\u{1}\u{7f}\u{1}"]]
        );
    }

    #[test]
    fn env_split_string_is_read() {
        assert_eq!(
            cmds("env -S 'rm -rf x'"),
            vec![vec!["env", "rm", "-rf", "x"]]
        );
        assert_eq!(
            cmds("env --split-string='git push' origin"),
            vec![vec!["env", "git", "push", "origin"]]
        );
    }

    #[test]
    fn shell_options_with_values_are_skipped() {
        assert_eq!(
            cmds("bash -O extglob -c 'git push'"),
            vec![vec!["git", "push"]]
        );
        assert_eq!(
            cmds("bash --rcfile x -c 'git push'"),
            vec![vec!["git", "push"]]
        );
    }

    #[test]
    fn comments_and_continuations() {
        assert_eq!(cmds("ls # rm -rf x"), vec![vec!["ls"]]);
        assert_eq!(cmds("rm \\\n -rf x"), vec![vec!["rm", "-rf", "x"]]);
    }

    #[test]
    fn odd_input_does_not_panic() {
        for s in [
            "'",
            "\"",
            "$(",
            "`",
            "<<",
            "<<EOF",
            "<<-",
            "<<'",
            "<<\\",
            "$'",
            "$'\\",
            "$'\\x",
            "$'\\0",
            "env -S",
            "env -S'",
            "bash -c",
            "bash -O",
            "a\\",
            "$(cat <<EOF\n",
            "cat <<EOF\n",
            "cat <<EOF\nEOF",
            "\"$(\"",
            "`\\",
            "é$'é' <<é\né\n$(é",
            "x=$(cat <<'A'\n)\nA\n)",
        ] {
            let _ = simple_commands(s);
        }
    }

    #[test]
    fn empty_input_gives_nothing() {
        assert!(simple_commands("").is_empty());
        assert!(simple_commands(" ; && ").is_empty());
    }
}
