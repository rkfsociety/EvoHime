//! Structural analysis of shell command text.
//!
//! The policy must decide what a command does without executing it. Splitting
//! on separators alone misreads quoted text (`echo "a; b"`) and environment
//! prefixes (`RUSTFLAGS=-C... cargo test`). This module tokenizes a command
//! line into simple commands the way a POSIX-like shell does, conservatively:
//! anything it cannot reason about (substitutions, subshells, brace groups) is
//! reported as opaque so callers treat it as unknown rather than as safe.

/// One simple command extracted from a command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SimpleCommand {
    /// Words after environment assignments were removed.
    pub words: Vec<Word>,
    /// Environment assignments that prefix the command (`KEY=value`).
    pub assignments: Vec<(String, String)>,
    /// Redirection targets (`out.log`, `&1`) found in the command.
    pub redirects: Vec<String>,
    /// The command contains syntax the tokenizer does not model.
    pub opaque: bool,
}

/// A command word and whether it was quoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// Text of the word with quotes removed.
    pub text: String,
    /// The word was written in quotes; glob and expansion do not apply to it.
    pub quoted: bool,
}

impl Word {
    /// Builds a word with the given quoting.
    pub fn new(text: impl Into<String>, quoted: bool) -> Self {
        Self {
            text: text.into(),
            quoted,
        }
    }
}

/// Splits a command line into simple commands.
///
/// Recognizes single and double quotes, backslash escapes, environment
/// assignment prefixes, `;`, `&&`, `||`, `|`, newlines, comments and the
/// `env` utility prefix. Command substitution `$(...)`, backticks, brace
/// groups and subshells mark the containing command as opaque.
pub fn parse_command_line(command: &str) -> Vec<SimpleCommand> {
    let mut commands: Vec<SimpleCommand> = Vec::new();
    let mut current = SimpleCommand::default();
    let mut word = String::new();
    let mut word_started = false;
    let mut word_quoted = false;
    let mut chars = command.chars().peekable();

    fn push_word(word: &mut String, started: &mut bool, quoted: bool, current: &mut SimpleCommand) {
        if *started {
            current.words.push(Word::new(std::mem::take(word), quoted));
            *started = false;
        }
    }

    fn push_command(
        word: &mut String,
        started: &mut bool,
        quoted: bool,
        current: &mut SimpleCommand,
        commands: &mut Vec<SimpleCommand>,
    ) {
        push_word(word, started, quoted, current);
        if !current.words.is_empty() || !current.assignments.is_empty() || current.opaque {
            commands.push(std::mem::take(current));
        }
    }

    fn skip_balanced(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
        let mut depth = 1usize;
        for inner in chars.by_ref() {
            match inner {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn redirection_target(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
        let mut target = String::new();
        while chars.peek().is_some_and(|next| matches!(*next, ' ' | '\t')) {
            chars.next();
        }
        if chars.peek() == Some(&'&') {
            target.push('&');
            chars.next();
        }
        while let Some(&next) = chars.peek() {
            if next.is_whitespace() || matches!(next, ';' | '|' | '&' | '<' | '>') {
                break;
            }
            target.push(next);
            chars.next();
        }
        target
    }

    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                word_started = true;
                if let Some(&next) = chars.peek() {
                    if next.is_whitespace()
                        || matches!(next, '\\' | '\'' | '"' | ';' | '|' | '&' | '$' | '`')
                    {
                        word.push(next);
                        chars.next();
                    } else {
                        word.push('\\');
                    }
                }
            }
            '\'' => {
                word_started = true;
                word_quoted = true;
                for inner in chars.by_ref() {
                    if inner == '\'' {
                        break;
                    }
                    word.push(inner);
                }
            }
            '"' => {
                word_started = true;
                word_quoted = true;
                loop {
                    match chars.next() {
                        Some('"') | None => break,
                        Some('\\') => {
                            if let Some(next) = chars.next() {
                                word.push(next);
                            }
                        }
                        Some(inner) => word.push(inner),
                    }
                }
            }
            '#' if !word_started => {
                for inner in chars.by_ref() {
                    if inner == '\n' {
                        push_command(
                            &mut word,
                            &mut word_started,
                            word_quoted,
                            &mut current,
                            &mut commands,
                        );
                        word_quoted = false;
                        break;
                    }
                }
            }
            ';' | '\n' | '\r' => {
                push_command(
                    &mut word,
                    &mut word_started,
                    word_quoted,
                    &mut current,
                    &mut commands,
                );
                word_quoted = false;
            }
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
                push_command(
                    &mut word,
                    &mut word_started,
                    word_quoted,
                    &mut current,
                    &mut commands,
                );
                word_quoted = false;
            }
            '|' => {
                if chars.peek() == Some(&'|') {
                    chars.next();
                }
                push_command(
                    &mut word,
                    &mut word_started,
                    word_quoted,
                    &mut current,
                    &mut commands,
                );
                word_quoted = false;
            }
            '(' if !word_started => {
                current.opaque = true;
                skip_balanced(&mut chars);
            }
            '$' => {
                word_started = true;
                if chars.peek() == Some(&'(') {
                    chars.next();
                    current.opaque = true;
                    skip_balanced(&mut chars);
                } else {
                    word.push('$');
                }
            }
            '`' => {
                current.opaque = true;
                for inner in chars.by_ref() {
                    if inner == '`' {
                        break;
                    }
                }
            }
            '{' if !word_started => current.opaque = true,
            '<' | '>' if word_started && word.chars().all(|c| c.is_ascii_digit()) => {
                word.clear();
                word_started = false;
                word_quoted = false;
                if c == '>' && chars.peek() == Some(&'>') {
                    chars.next();
                }
                let target = redirection_target(&mut chars);
                if target.is_empty() {
                    current.opaque = true;
                } else {
                    current.redirects.push(target);
                }
            }
            '<' if !word_started => {
                let target = redirection_target(&mut chars);
                if target.is_empty() {
                    current.opaque = true;
                } else {
                    current.redirects.push(target);
                }
            }
            '>' if !word_started => {
                if chars.peek() == Some(&'>') {
                    chars.next();
                }
                let target = redirection_target(&mut chars);
                if target.is_empty() {
                    current.opaque = true;
                } else {
                    current.redirects.push(target);
                }
            }
            c if c.is_whitespace() => {
                push_word(&mut word, &mut word_started, word_quoted, &mut current);
                word_quoted = false;
            }
            c => {
                word.push(c);
                word_started = true;
            }
        }
    }
    push_command(
        &mut word,
        &mut word_started,
        word_quoted,
        &mut current,
        &mut commands,
    );
    for command in &mut commands {
        finalize_command(command);
    }
    commands.retain(|command| !command.words.is_empty() || command.opaque);
    commands
}

/// Moves leading `KEY=value` words into assignments and resolves the `env`
/// utility prefix. A command that only assigns variables is dropped.
fn finalize_command(command: &mut SimpleCommand) {
    loop {
        let Some(first) = command.words.first() else {
            return;
        };
        if !first.quoted {
            if let Some((key, value)) = assignment_split(&first.text) {
                command.assignments.push((key, value));
                command.words.remove(0);
                continue;
            }
            let bare = first.text.rsplit(['/', '\\']).next().unwrap_or(&first.text);
            if bare.eq_ignore_ascii_case("env") {
                command.words.remove(0);
                while command
                    .words
                    .first()
                    .is_some_and(|word| word.text.starts_with('-') && !word.quoted)
                {
                    let flag = command.words.remove(0).text;
                    if matches!(flag.as_str(), "-u" | "--unset" | "-S" | "--split-string") {
                        command.opaque = true;
                        break;
                    }
                }
                continue;
            }
        }
        break;
    }
}

fn assignment_split(word: &str) -> Option<(String, String)> {
    let (key, value) = word.split_once('=')?;
    let mut chars = key.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((key.to_owned(), value.to_owned()))
}

/// Returns the program name of a simple command, without a path prefix.
pub fn program_name(command: &SimpleCommand) -> Option<&str> {
    command
        .words
        .first()
        .map(|word| word.text.rsplit(['/', '\\']).next().unwrap_or(&word.text))
}

/// Returns the lowercase program name (without path or `.exe`) and its arguments.
pub fn program_and_args(command: &SimpleCommand) -> Option<(String, Vec<String>)> {
    let program = program_name(command)?;
    let program = program
        .strip_suffix(".exe")
        .unwrap_or(program)
        .to_ascii_lowercase();
    let args = command
        .words
        .iter()
        .skip(1)
        .map(|word| word.text.clone())
        .collect();
    Some((program, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programs(command: &str) -> Vec<String> {
        parse_command_line(command)
            .iter()
            .filter_map(program_name)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn splits_on_all_separators_and_keeps_quoted_separators() {
        assert_eq!(
            programs("git status; cargo test && npm run build || echo done"),
            ["git", "cargo", "npm", "echo"]
        );
        assert_eq!(programs("echo \"a; b\""), ["echo"]);
        assert_eq!(programs("echo 'x | y'"), ["echo"]);
        assert_eq!(programs("git log\nnpm test"), ["git", "npm"]);
        assert_eq!(programs("ls | grep foo"), ["ls", "grep"]);
        assert_eq!(programs("git status # cargo test"), ["git"]);
    }

    #[test]
    fn env_prefixes_and_assignments_are_not_programs() {
        let commands = parse_command_line("RUSTFLAGS=-Copt-level=3 cargo test");
        assert_eq!(commands.len(), 1);
        let (program, args) = program_and_args(&commands[0]).expect("cargo");
        assert_eq!(program, "cargo");
        assert_eq!(args, ["test"]);
        assert_eq!(
            commands[0].assignments[0],
            ("RUSTFLAGS".to_owned(), "-Copt-level=3".to_owned())
        );

        let commands = parse_command_line("env FOO=1 bar --flag");
        let (program, args) = program_and_args(&commands[0]).expect("bar");
        assert_eq!(program, "bar");
        assert_eq!(args, ["--flag"]);
        assert_eq!(
            commands[0].assignments[0],
            ("FOO".to_owned(), "1".to_owned())
        );

        assert!(parse_command_line("FOO=1").is_empty());
        assert_eq!(programs("export FOO=1"), ["export"]);
    }

    #[test]
    fn redirections_are_collected_and_empty_targets_are_opaque() {
        let commands = parse_command_line("cargo test > out.log 2>&1");
        let (program, _) = program_and_args(&commands[0]).expect("cargo");
        assert_eq!(program, "cargo");
        assert_eq!(commands[0].redirects, ["out.log", "&1"]);

        let commands = parse_command_line("echo hi >");
        assert!(commands[0].opaque);
    }

    #[test]
    fn substitutions_and_groups_are_opaque() {
        for command in [
            "cargo $(echo test)",
            "cargo `echo test`",
            "{ cargo test; }",
            "(cargo test)",
            "env -S \"cargo test\"",
        ] {
            let commands = parse_command_line(command);
            assert!(commands.iter().any(|item| item.opaque), "{command}");
        }
    }

    #[test]
    fn program_name_ignores_path_and_exec_suffix() {
        let commands = parse_command_line("C:\\tools\\cargo.exe build");
        let (program, args) = program_and_args(&commands[0]).expect("cargo");
        assert_eq!(program, "cargo");
        assert_eq!(args, ["build"]);
    }
}
