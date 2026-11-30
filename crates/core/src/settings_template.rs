//! Strict diagnostic reading of a `kendex.settings.toml.example`.
//!
//! [`crate::settings_seed::extract_env_entries`] is the lenient reader
//! seeding runs: it takes whatever it recognizes and says nothing about the
//! rest, which is what seeding needs and what leaves an author's mistake to
//! surface in somebody else's shell. This is the other reader over the same
//! bytes, locating every defect and printing nothing. `kendex marketplace
//! check` reads its findings; the app's settings view
//! ([`crate::settings_view`]) reads both.
//!
//! The grammar is the shell loaders', not this reader's opinion. A
//! template's `[env]` table is judged against what
//! `skills/*/scripts/lib/kendex-env.sh` and
//! `skills/*/scripts/lib/settings.sh` read, wherever its keys land: a lone
//! `[name]` header, a key spelled as a shell identifier, a value that is
//! one basic string without escapes or one literal string, and after that value
//! nothing but the required marker. A line those loaders refuse or
//! silently skip is a finding here, as are the rules only a template has —
//! a comment block over every key, the optional `# values:` line inside
//! one, nothing assigned outside the two tables it may declare, and that
//! marker, whose spelling `crate::settings_seed::marks_required`
//! decides for seeder and check alike. The corpus in
//! `crates/core/tests/fixtures/settings-grammar.tsv` runs reader and
//! loaders against the same samples, so the two cannot drift apart unseen.
//!
//! A template declares two tables and no third. `[env]` is the public
//! one, whose entries seeding copies into the consumer's
//! `kendex.settings.toml`. `[secrets]` declares the keys a package reads
//! as credentials: a key name, the comment block explaining what it
//! enables, and the `# required` marker where the package refuses to run
//! without it. Its assignments carry the empty string and nothing else —
//! a value there is a finding, so no template can ship a credential, a
//! placeholder or a default that a public write route would then copy.
//! Nothing under `[secrets]` is ever seeded: what a secret is worth is a
//! value the consumer supplies to their own private env file, through
//! [`crate::settings_secret`].
//!
//! The line walk that finds the defects is [`mod@scan`]; here are the types it
//! reports in and the read that runs it. It is line-based because comments
//! are content: a key's comment block is what seeding writes beside it, and
//! a TOML parser drops comments on the floor. TOML parsing is the catch-all
//! underneath, and both are reported: where the two land on one line they are one defect
//! said twice, and the scan's telling — which names the key — is the one
//! kept; anywhere else they are two defects, and reporting one would send
//! the author back for the other.
//!
//! One limit, and it is the parser's: `toml::de::Error` holds a single
//! message and a single span, and the crate exposes no way to ask for
//! more, so a file with two independent syntax errors gives up the second
//! only once the first is fixed. Everything the scan owns — every key, and
//! every way one key is wrong — comes out in one read.

use std::collections::BTreeSet;

use crate::settings_seed::SETTINGS_TEMPLATE;

/// Where a skill's template stands for one scope: the bytes it ships, that
/// it ships none, why nothing there could read one, or why the skill
/// declares nothing there. Whether there is a
/// template to read is a different question from what one says, and only a
/// scope pass can answer it — [`crate::engine::settings_templates`] does,
/// and [`crate::settings_view`] reads the answer through this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSource {
    /// The template's bytes, as the skill's source ships them.
    Text(String),
    /// The skill ships no `kendex.settings.toml.example`.
    Absent,
    /// Nothing there could read one, and why: what it declares is unknown.
    Unreadable(String),
    /// The skill is installed here in no form that reads a setting —
    /// switched off, or held by no tool here — so it declares nothing
    /// here, and why. Its template was not read.
    Inactive(String),
}

/// What a settings notice knows about one installation. A catalog read
/// can supply its default when the installed template cannot be verified.
#[derive(PartialEq, Eq)]
pub(crate) enum TemplateEvidence {
    Verified(TemplateSource),
    Catalog(TemplateSource),
}

/// A defect at a place in the template, with what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TemplateFinding {
    /// 1-based line; 0 where the whole file is the subject.
    pub line: u32,
    pub problem: String,
    pub fix: String,
}

/// One well-formed `[env]` row, decoded — what the app's settings view
/// shows beside a key. The catalog check reads findings only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateEntry {
    pub key: String,
    /// The comment block above the key, `#` markers stripped, in order.
    pub comment: Vec<String>,
    /// The default with its quotes removed. Basic strings accept no
    /// escapes. Literal strings keep every byte between their quotes.
    pub value: String,
    /// The values the comment block's `# values:` line lists, in the order
    /// it lists them. Empty where the block carries no such line, which is
    /// a key whose value is free text.
    pub values: Vec<String>,
    /// 1-based first and last line of the comment block.
    pub comment_span: (u32, u32),
    /// 1-based line the assignment sits on.
    pub line: u32,
}

/// One `[secrets]` row: a key the package reads as a credential, declared
/// without one. A secret declaration carries metadata and nothing else —
/// no default, no placeholder — so there is no value member here to
/// publish a credential through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretEntry {
    pub key: String,
    /// The comment block above the key, `#` markers stripped, in order.
    pub comment: Vec<String>,
    /// Whether the package refuses to run without the key. Read from the
    /// same `# required` marker `[env]` uses, so an author spells one
    /// rule in one way.
    pub required: bool,
    /// 1-based line the declaration sits on.
    pub line: u32,
}

/// What one template amounts to: every row that decoded, every secret it
/// declares, and every defect. A clean file has an empty `findings`; the
/// three are reported together so a reader with one bad key still sees
/// the others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateRead {
    pub entries: Vec<TemplateEntry>,
    pub secrets: Vec<SecretEntry>,
    pub findings: Vec<TemplateFinding>,
    /// Every key the author assigns under `[secrets]`, whatever is wrong
    /// with the line that does it. `secrets` holds only the rows that
    /// decoded, so a reader that must keep a credential's value out of
    /// what it prints reads this instead: a defective row is still the
    /// author saying the key holds one.
    pub secret_keys: BTreeSet<String>,
}

/// Whether a shell can export this name.
///
/// One predicate for every reader of a key: the template check, which
/// refuses a declaration nothing would read, and the private env file's
/// reader ([`crate::settings_secret::env_file`]), which has to see every
/// name a loader sees or it appends a second assignment of a key that is
/// already there. The shell loaders match `^[A-Za-z_][A-Za-z0-9_]*$` and
/// skip every other name in silence, so this is that rule and nothing
/// else.
pub fn is_env_name(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The prefix `kendex-env.sh` keeps for its own variables. It assigns each
/// key while it is still running, so it refuses a key in either project
/// file that starts with this, and a template declaring one is a finding:
/// the key would fail every load of the file it lands in.
const LOADER_PREFIX: &str = "_kendex_";

/// How a comment block says a key takes one of a fixed set of values.
const VALUES_PREFIX: &str = "values:";

/// The bar-separated list where this comment line is the values
/// declaration, `#` marker stripped as [`TemplateEntry::comment`] carries
/// it. `# values: a | b | c` names the values the key takes, in the order
/// the app offers them, with the default among them; a block carrying no
/// such line is a key whose value a person types.
///
/// One reader for both sides of the line: the scan that parses the list
/// and [`crate::settings_view`], which keeps the declaration out of the
/// explainer it shows beside the picker. A second spelling of the prefix
/// is a second answer to which lines are prose.
pub fn values_line(said: &str) -> Option<&str> {
    said.strip_prefix(VALUES_PREFIX)
}

/// The default one assignment line carries, or `None` where the value is a
/// shape the shell loaders refuse. Both halves are
/// [`crate::settings_toml`]'s — where the line's top-level `=` falls, and
/// which values are readable — so the seeding conflict notes, the strict
/// scan and the editor's span can never disagree about a default.
pub fn decoded_value(line: &str) -> Option<String> {
    let (_, value) = crate::settings_toml::assignment_of(line)?;
    crate::settings_toml::decoded(value)
}

/// Read one template strictly. Findings, then rows for whatever decoded.
pub fn read(text: &str) -> TemplateRead {
    let (mut read, syntax) = scan(text);
    let Err(error) = text.parse::<toml::Table>() else {
        return read;
    };
    // The scan and the parser often describe one defect from two sides: a
    // duplicate key is a TOML error too, and the scan's version names the
    // key where the parser's is generic. The precise telling is the one to
    // keep — but only where the scan's finding is about this line's SYNTAX.
    //
    // A line carries more than one finding now, and most of them are not
    // syntax at all: a key with no comment block above it is a template
    // rule, and a line can be badly commented AND badly spelled at once.
    // Keying on the line alone would take the second defect away, which is
    // the round it was meant to save.
    let line = error.span().map(|span| line_at(text, span.start));
    if line.is_some_and(|line| syntax.contains(&line)) {
        return read;
    }
    read.findings.push(TemplateFinding {
        line: line.unwrap_or(0),
        problem: format!("this is not valid TOML: {}", error.message()),
        fix: format!("fix the syntax so {SETTINGS_TEMPLATE} parses"),
    });
    // Findings read in file order, wherever the parser's landed.
    read.findings.sort_by_key(|finding| finding.line);
    read
}

/// The 1-based line a byte offset falls on. Counted from terminators, not
/// from `lines()`: an offset at the very start of a line has a prefix
/// ending in `\n`, which `lines()` does not count as a line of its own.
fn line_at(text: &str, offset: usize) -> u32 {
    line_number(
        text.as_bytes()[..offset.min(text.len())]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count(),
    )
}

/// A 0-based index as the 1-based line a finding names. Line numbers cross
/// into the app, where the boundary counts in 32 bits; a file long enough
/// to saturate one is past anything a person reads a finding about.
fn line_number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

mod scan;
use scan::scan;

#[cfg(test)]
mod tests;
