//! Reads shell commands far enough to say whether they only read. In doubt they do not.

/// What a part of a command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    Reads,
    /// Changes nothing, but shows nothing of the project either.
    Harmless,
    Other,
}

/// Programs that only read, whatever their arguments are.
const READERS: [&str; 10] = ["cat", "head", "tail", "nl", "wc", "grep", "egrep", "fgrep", "ls", "rg"];
const HARMLESS: [&str; 8] = ["cd", "echo", "printf", "pwd", "true", "cut", "tr", "sort"];
const GIT_READERS: [&str; 5] = ["log", "show", "diff", "grep", "blame"];
/// Starts of arguments that write or run something. Long options can be shortened.
const REFUSED: [(&str, &[&str]); 4] = [
    ("rg", &["--pre", "--hostname-bin"]),
    ("sort", &["--o", "--co"]),
    ("find", &["-exec", "-ok", "-delete", "-fprint", "-fls"]),
    ("git", &["--ou", "--op", "--ext", "-O"]),
];
/// Programs whose output names files.
const SEARCHERS: [&str; 7] = ["grep", "egrep", "fgrep", "rg", "find", "ls", "git"];

pub fn is_searcher(program: &str) -> bool {
    SEARCHERS.contains(&program)
}

/// Whether every part is known to write nothing, and at least one of them reads.
pub fn only_reads(parts: &[Vec<String>]) -> bool {
    let effects: Vec<Effect> = parts.iter().map(|part| effect(part)).collect();
    effects.contains(&Effect::Reads) && !effects.contains(&Effect::Other)
}

fn effect(part: &[String]) -> Effect {
    let Some((program, args)) = part.split_first() else { return Effect::Other };
    let program = program.as_str();
    let refused = REFUSED.iter().filter(|(name, _)| *name == program).flat_map(|(_, starts)| *starts);
    if refused.into_iter().any(|start| args.iter().any(|arg| arg.starts_with(start))) {
        return Effect::Other;
    }
    let known = match program {
        "find" => true,
        "git" => git_reads(args),
        "sed" => sed_prints(args),
        _ => READERS.contains(&program),
    };
    // `-o` of sort can be joined with other short options.
    let writes = program == "sort" && args.iter().any(|a| a.starts_with('-') && a.contains('o'));
    match known {
        true => Effect::Reads,
        false if HARMLESS.contains(&program) && !writes => Effect::Harmless,
        false => Effect::Other,
    }
}

fn git_reads(args: &[String]) -> bool {
    let mut args = args.iter().map(String::as_str);
    loop {
        match args.next() {
            Some("--no-pager" | "-P") => {}
            Some("-C") => drop(args.next()),
            Some(command) => return GIT_READERS.contains(&command),
            None => return false,
        }
    }
}

/// `sed -n` with scripts like `5p`, `1,20p` or `/start/,$p`. Others can write files or run commands.
fn sed_prints(args: &[String]) -> bool {
    let (mut quiet, mut scripts, mut operands) = (false, Vec::new(), Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.strip_prefix('-').filter(|flags| !flags.is_empty()) {
            None => operands.push(arg),
            Some(flags) if flags.chars().all(|c| "nErse".contains(c)) => {
                quiet |= flags.contains('n');
                match flags.find('e') {
                    Some(at) if at + 1 == flags.len() => scripts.extend(args.next()),
                    Some(_) => return false,
                    None => {}
                }
            }
            Some(_) => return false,
        }
    }
    if scripts.is_empty() {
        scripts.extend(operands.first());
    }
    quiet && !scripts.is_empty() && scripts.iter().all(|s| s.split([';', '\n']).all(|step| prints(step.trim())))
}

fn prints(step: &str) -> bool {
    let Some(addresses) = step.strip_suffix(['p', 'q', '=']) else { return step.is_empty() };
    let Some(mut rest) = address(addresses) else { return false };
    if let Some(second) = rest.strip_prefix(',') {
        let Some(after) = address(second.strip_prefix('+').unwrap_or(second)) else { return false };
        rest = after;
    }
    rest.trim().is_empty()
}

/// What follows an address: a line number, `$`, a pattern, or nothing.
fn address(text: &str) -> Option<&str> {
    if let Some(pattern) = text.strip_prefix('/') {
        let end = pattern.find('/')?;
        return (!pattern[..end].contains('\\')).then(|| &pattern[end + 1..]);
    }
    Some(text.strip_prefix('$').unwrap_or_else(|| text.trim_start_matches(|c: char| c.is_ascii_digit())))
}

/// The words of every simple command. `None` if the command has something whose effect cannot be seen here:
/// output into a file, variables, substitutions, here-documents, subshells.
pub fn parts(command: &str) -> Option<Vec<Vec<String>>> {
    let mut parts = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '\n' => {}
                escaped => word.get_or_insert_default().push(escaped),
            },
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        '`' => return None,
                        '$' if expands(chars.peek()) => return None,
                        c => word.push(c),
                    }
                }
            }
            '$' if expands(chars.peek()) || matches!(chars.peek(), Some('\'' | '"')) => return None,
            '`' | '(' | ')' => return None,
            // `{-delete,}` would become an option. After a start that is no option it can only be a name.
            '{' if word.as_ref().is_none_or(|w| w.is_empty() || (w.starts_with('-') && !w.contains('='))) => {
                return None;
            }
            '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '>' => redirect(&mut chars, &mut word, &mut parts)?,
            '&' if chars.next_if_eq(&'>').is_some() => redirect(&mut chars, &mut word, &mut parts)?,
            '<' => {
                if matches!(chars.peek(), Some('<' | '(' | '>' | '&')) {
                    return None;
                }
                // The file that is read becomes an argument.
                end_word(&mut word, &mut parts);
            }
            ';' | '\n' | '|' | '&' => {
                chars.next_if(|next| (c == '|' && matches!(next, '|' | '&')) || (c == '&' && *next == '&'));
                end_word(&mut word, &mut parts);
                parts.push(Vec::new());
            }
            c if c.is_whitespace() => end_word(&mut word, &mut parts),
            c => word.get_or_insert_default().push(c),
        }
    }
    end_word(&mut word, &mut parts);
    parts.retain(|part| !part.is_empty());
    Some(parts)
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn expands(next: Option<&char>) -> bool {
    next.is_some_and(|c| c.is_alphanumeric() || "_{([?@*#!$-".contains(*c))
}

fn end_word(word: &mut Option<String>, parts: &mut [Vec<String>]) {
    if let (Some(word), Some(part)) = (word.take(), parts.last_mut()) {
        part.push(word);
    }
}

/// After `>`: only another stream or `/dev/null` is allowed as the target.
fn redirect(chars: &mut Chars<'_>, word: &mut Option<String>, parts: &mut [Vec<String>]) -> Option<()> {
    // The number of the stream, as in `2>`.
    word.take_if(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()));
    end_word(word, parts);
    chars.next_if(|c| matches!(c, '>' | '|'));
    let is_stream = chars.next_if_eq(&'&').is_some();
    while !is_stream && chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
    let mut target = String::new();
    while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !";|&<>()".contains(*c)) {
        target.push(c);
    }
    let allowed = if is_stream {
        target == "-" || (!target.is_empty() && target.chars().all(|c| c.is_ascii_digit()))
    } else {
        target == "/dev/null"
    };
    allowed.then_some(())
}
