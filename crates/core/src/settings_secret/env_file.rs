//! The project's private env file, as data.
//!
//! Two loaders read this file and neither is this one. The shared
//! `kendex-env.sh` reads it as data and never runs it: each line is blank,
//! a `#` comment or `[export ]KEY=VALUE`, the value read as the shell would
//! read it, and any other line fails the load. Deep Research's
//! `loadEnvFile` matches `NAME=rest` per line and strips one matching pair
//! of surrounding quotes. kendex reads it a third way, as text, and never
//! runs it: sourcing a file to find out what is in it would execute
//! whatever somebody put there, on the app's own account, to answer a
//! question about presence.
//!
//! So the writing shape is chosen to mean the same thing to all three.
//! `KEY='value'` is a POSIX single-quoted string — `kendex-env.sh` takes
//! every byte inside it literally, Deep Research strips the pair and takes the rest
//! literally, and this module reads it back the same way. A single quote
//! is the one byte such a string cannot hold, and a value carrying one is
//! refused rather than escaped: the escape spellings the two loaders
//! accept are not the same set, so there is no encoding of it that both
//! read as written.
//!
//! What kendex may rewrite is narrower than what it can read. A line this
//! module did not write — an `export`, an expansion, a value carrying a
//! comment — means something to a loader that the replacement would drop,
//! so the key is reported and left alone rather than rewritten into
//! kendex's own shape. What a public key reads as is the other question,
//! and [`loader_lines`] and [`loaded`] answer it in `kendex-env.sh`'s
//! grammar, whatever shape wrote the line.

use std::ops::Range;

/// The bytes a value may not contain, and why. Checked before any write,
/// so a value that reaches the file reads back as itself under every
/// loader.
pub fn check_value(value: &str) -> std::result::Result<(), String> {
    if value.is_empty() {
        return Err("an empty value is not a credential — clear the key instead".to_owned());
    }
    if value.contains('\n') || value.contains('\r') {
        return Err("a value is one line, and this one has a line break in it".to_owned());
    }
    if value.contains('\'') {
        return Err(
            "kendex writes a secret between single quotes, and a single-quoted string cannot hold one"
                .to_owned(),
        );
    }
    if let Some(control) = value.chars().find(|c| c.is_control()) {
        return Err(format!(
            "a value cannot hold a control character, and this one holds {}",
            control.escape_debug()
        ));
    }
    Ok(())
}

/// One assignment, written the way every reader of this file agrees on.
/// Callers check the value first; a value this cannot encode faithfully
/// would be a silent difference between what was typed and what loads.
pub fn assignment(key: &str, value: &str) -> String {
    format!("{key}='{value}'")
}

/// One line of the file that assigns a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub key: String,
    /// 1-based.
    pub line: u32,
    /// Byte range of the whole line, its terminator included.
    pub span: Range<usize>,
    /// What kendex may do with this line.
    pub shape: Shape,
}

/// What one assignment line is, to kendex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A single-quoted value kendex may write over.
    Holds,
    /// A single-quoted empty value kendex may write over. No loader ends
    /// with a credential: Deep Research assigns the empty string and
    /// takes it as missing, the shell leaves the name holding nothing,
    /// and [`check_value`] refuses writing one. So the key stands where a
    /// key no line assigns stands.
    Empty,
    /// A shape kendex does not itself write — an `export`, an expansion,
    /// a double-quoted or bare value, a trailing comment. Replacing one
    /// would change what the shell does with the line, not only what the
    /// value is.
    Foreign,
}

/// Every assignment the file makes, in file order.
///
/// Read the way both loaders find a key: a name at the head of a line,
/// an `=`, and whatever follows. Deep Research allows leading whitespace
/// and the shell allows a leading `export`, so both are recognised here —
/// a key kendex failed to see would be appended a second time, and the
/// later line is what wins in both loaders.
pub fn assignments(text: &str) -> Vec<Assignment> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let span = at..at + raw.len();
        at = span.end;
        let Some((key, rest, plain)) = split_assignment(line_content(raw)) else {
            continue;
        };
        out.push(Assignment {
            key: key.to_owned(),
            line: u32::try_from(index + 1).unwrap_or(u32::MAX),
            span,
            shape: shape_of(plain, rest),
        });
    }
    out
}

/// The name a line assigns, what it assigns to it, and whether the line
/// carries nothing but that assignment — no leading whitespace and no
/// `export`, which are the two shapes both loaders read and kendex does
/// not write.
fn split_assignment(content: &str) -> Option<(&str, &str, bool)> {
    let trimmed = content.trim_start_matches([' ', '\t']);
    let plain = trimmed.len() == content.len();
    let (rest, plain) = match trimmed.strip_prefix("export") {
        Some(after) if after.starts_with([' ', '\t']) => {
            (after.trim_start_matches([' ', '\t']), false)
        }
        _ => (trimmed, plain),
    };
    let (key, value) = rest.split_once('=')?;
    // Deep Research allows whitespace between the name and the `=`; the
    // shell does not, and neither does kendex.
    let named = key.trim_end_matches([' ', '\t']);
    if !crate::settings_template::is_env_name(named) {
        return None;
    }
    Some((named, value, plain && named.len() == key.len()))
}

/// What one line is, given whether the line around the `=` is one this
/// module writes and the text after it.
fn shape_of(plain: bool, value: &str) -> Shape {
    if !plain {
        return Shape::Foreign;
    }
    match single_quoted(value) {
        Some("") => Shape::Empty,
        Some(_) => Shape::Holds,
        None => Shape::Foreign,
    }
}

/// The text a single-quoted value holds, where the text after the `=` is
/// one this module could have written: a single-quoted string holding no
/// quote of its own, and nothing after it. Every other shape — an
/// expansion, a double-quoted string, a bare word, a trailing comment —
/// is something the shell acts on, and replacing it with a quoted literal
/// would change the line's meaning rather than its value.
fn single_quoted(value: &str) -> Option<&str> {
    value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .filter(|inside| !inside.contains('\''))
}

/// One line `kendex-env.sh` reads as an assignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderLine<'a> {
    key: &'a str,
    /// 1-based.
    line: u32,
    /// The text after the `=`.
    raw: &'a str,
    export: bool,
}

/// Why `kendex-env.sh` loads nothing from this file, whichever keys its
/// caller asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unloadable {
    pub problem: String,
    /// 1-based.
    pub line: u32,
}

/// The file as `kendex_read_env_file` walks it before it reads any value:
/// every line is blank, a `#` comment or `[export ]NAME=...`, each
/// trimmed. A leading byte-order mark (`kendex_bom_guard`) or any other
/// line fails the load for every caller, so it fails here for every key,
/// not only the one a caller asks about.
pub fn loader_lines(text: &str) -> std::result::Result<Vec<LoaderLine<'_>>, Unloadable> {
    if text.starts_with('\u{FEFF}') {
        return Err(Unloadable {
            problem: "the file opens with a byte-order mark, so the shared loader reads none of it"
                .to_owned(),
            line: 1,
        });
    }
    let mut out = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let content = raw.trim_matches([' ', '\t', '\r', '\n']);
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let (export, rest) = match content.strip_prefix("export") {
            Some(after) if after.starts_with(shell_space) => {
                (true, after.trim_start_matches(shell_space))
            }
            _ => (false, content),
        };
        match rest.split_once('=') {
            Some((key, raw)) if crate::settings_template::is_env_name(key) => {
                out.push(LoaderLine {
                    key,
                    line,
                    raw,
                    export,
                });
            }
            _ => {
                return Err(Unloadable {
                    problem: "the line is not blank, a comment or NAME=value, so the shared loader reads none of the file".to_owned(),
                    line,
                });
            }
        }
    }
    Ok(out)
}

/// What the shared shell loader, `kendex-env.sh`, sets one key to from
/// this file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded {
    /// No line assigns it.
    Absent,
    /// The value of the last line assigning it, which is the one that
    /// lands.
    Value(String),
    /// A line assigning it holds a value the loader refuses, which fails
    /// the load of every caller asking for this key.
    Refused { problem: String, lines: Vec<u32> },
}

/// What `kendex-env.sh` loads for `key`, given the file's
/// [`loader_lines`]: a port of `kendex_env_line_value`, which reads a
/// bare word, a quoted string, and either with a trailing comment.
///
/// This is content, not presence. Only a public key's value may be asked
/// for: a caller asking about a key some package declares under
/// `[secrets]` would put a credential in its answer.
pub fn loaded(lines: &[LoaderLine<'_>], key: &str) -> Loaded {
    let mut value = None;
    for one in lines.iter().filter(|one| one.key == key) {
        match value_word(one.raw, one.export) {
            Some(read) => value = Some(read),
            None => {
                return Loaded::Refused {
                    problem: "the shared loader refuses this value, so no script asking for the key loads anything from this file".to_owned(),
                    lines: vec![one.line],
                };
            }
        }
    }
    value.map_or(Loaded::Absent, Loaded::Value)
}

/// `kendex_env_line_value`: what the shell reads as the literal text of
/// one assignment's right-hand side, or `None` where it would run a
/// command, expand a name or split words.
fn value_word(raw: &str, export: bool) -> Option<String> {
    let end = raw
        .find(|c: char| shell_space(c) || "\"'$`\\&;|()<>".contains(c))
        .unwrap_or(raw.len());
    let (word, after) = raw.split_at(end);
    let comment = after.trim_start_matches(shell_space);
    if after.is_empty() || (comment.len() < after.len() && comment.starts_with('#')) {
        // Tildes expand at the start of an assignment word and after a
        // colon, and an export argument brace-expands.
        if word.starts_with('~') || word.contains(":~") || (export && word.contains('{')) {
            return None;
        }
        return Some(word.to_owned());
    }
    let quote = raw.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    // A `#` touching the closing quote is part of the shell's word, not a
    // comment, so the loader refuses the line rather than drop it.
    let close = raw[1..].find(quote)?;
    if raw[1 + close + 1..].starts_with('#') {
        return None;
    }
    let value = crate::settings_toml::decoded(raw)?;
    (quote == '\'' || !value.contains(['$', '`'])).then_some(value)
}

/// The bytes `[[:space:]]` matches under the loader's C locale.
fn shell_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0B' | '\x0C' | '\r')
}

/// One line of the file without its terminator, LF or CRLF.
fn line_content(raw: &str) -> &str {
    let content = raw.strip_suffix('\n').unwrap_or(raw);
    content.strip_suffix('\r').unwrap_or(content)
}

/// Where one key stands in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// No line assigns it.
    Absent,
    /// One line assigns it a value, in a shape kendex may write over.
    At(Assignment),
    /// One line assigns it nothing, in a shape kendex may write over. No
    /// loader reads a credential out of it, so presence is answered as it
    /// is for a key no line assigns; the line is still carried, so a write
    /// replaces it rather than appending a second assignment under it.
    Empty(Assignment),
    /// Something assigns it and kendex cannot write it: more than one
    /// line, or one shape it does not write. The lines are what a person
    /// has to look at to settle it.
    Blocked { problem: String, lines: Vec<u32> },
}

impl Standing {
    /// The line kendex may write over, where there is one. Both shapes it
    /// writes answer here: a write over an empty assignment replaces that
    /// line, rather than appending a second one the loaders would then
    /// disagree about.
    pub fn writable_line(&self) -> Option<&Assignment> {
        match self {
            Standing::At(at) | Standing::Empty(at) => Some(at),
            Standing::Absent | Standing::Blocked { .. } => None,
        }
    }
}

/// Where one key stands, given the file's assignments.
pub fn standing(assignments: &[Assignment], key: &str) -> Standing {
    let mine: Vec<&Assignment> = assignments.iter().filter(|one| one.key == key).collect();
    match mine.as_slice() {
        [] => Standing::Absent,
        // Both loaders take the last assignment of a key, so a second one
        // decides what loads and a third could be added under it forever.
        // Reported instead, with every line, so the person deletes the
        // ones they did not mean.
        [one] => match one.shape {
            Shape::Holds => Standing::At((*one).clone()),
            Shape::Empty => Standing::Empty((*one).clone()),
            Shape::Foreign => Standing::Blocked {
                problem: "it is assigned in a shape kendex does not write, and rewriting the line would change what the shell does with it".to_owned(),
                lines: vec![one.line],
            },
        },
        many => Standing::Blocked {
            problem: "it is assigned more than once, and the last assignment is the one that loads"
                .to_owned(),
            lines: many.iter().map(|one| one.line).collect(),
        },
    }
}

/// The file with one key set to one value: the assignment replaced where
/// there is one, appended where there is none.
///
/// Byte-faithful everywhere else. The terminator the appended line takes
/// is the file's own, so a CRLF file stays one, and a file that did not
/// end in a terminator gains one before the new line rather than joining
/// it to the last.
pub fn with_value(text: &str, key: &str, value: &str) -> String {
    let line = assignment(key, value);
    let assignments = assignments(text);
    let standing = standing(&assignments, key);
    if let Some(at) = standing.writable_line() {
        let terminator = terminator_of(&text[at.span.clone()]);
        let mut out = String::with_capacity(text.len() + line.len());
        out.push_str(&text[..at.span.start]);
        out.push_str(&line);
        out.push_str(terminator);
        out.push_str(&text[at.span.end..]);
        return out;
    }
    let terminator = crate::fs::line_terminator(text);
    let mut out = String::with_capacity(text.len() + line.len() + 2 * terminator.len());
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push_str(terminator);
    }
    out.push_str(&line);
    out.push_str(terminator);
    out
}

/// The file with one key's assignment gone, and every other byte where it
/// was.
pub fn without_key(text: &str, key: &str) -> String {
    let assignments = assignments(text);
    let standing = standing(&assignments, key);
    let Some(at) = standing.writable_line() else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..at.span.start]);
    out.push_str(&text[at.span.end..]);
    out
}

/// The terminator one line ends with, empty where the file ended there.
fn terminator_of(raw: &str) -> &str {
    if let Some(rest) = raw.strip_suffix("\r\n") {
        return &raw[rest.len()..];
    }
    match raw.ends_with('\n') {
        true => "\n",
        false => "",
    }
}
