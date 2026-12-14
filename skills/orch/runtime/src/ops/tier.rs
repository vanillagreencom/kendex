//! The cycle a work item runs at, and the brief verb that opens it.
//!
//! change-scope's launch arm (`change-scope launch`, beside the configured
//! `harness-only`) owns the classification: the class order, the ceilings,
//! the Expected delta, the path rules, the standard paths and the range.
//! This module owns what orch adds: a body with no Location line refused, the
//! paths judged as the admission's one touched-set function reads them over
//! the body and the brief the launch will be given, the count of those paths
//! and the range's changed paths, the cycle each class opens, the line a
//! launch brief carries, and the read of a body before it is filed. A class
//! the arm could not measure answers standard with the arm's cause: standard
//! is the widest cycle and grants nothing.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host;
use agent_runtime::settings as shared_settings;

use crate::settings::{Delivery, Flags, Settings};
use crate::validate::{self, Gate};

use super::admission::{self, ScopeRange};
use super::proof::Declaration;

const TAG: &str = "tier";
/// How long one run of the arm may take: a range read and its inventory
/// verdict included.
const READ: Duration = Duration::from_secs(120);

/// A cycle a work item runs at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cycle {
    Micro,
    Small,
    Standard,
}

impl Cycle {
    /// The cycle a class word names; a class no cycle runs at names none.
    pub fn parse(word: &str) -> Option<Cycle> {
        match word {
            "micro" => Some(Cycle::Micro),
            "small" => Some(Cycle::Small),
            "standard" => Some(Cycle::Standard),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Cycle::Micro => "micro",
            Cycle::Small => "small",
            Cycle::Standard => "standard",
        }
    }

    /// The orch command the launch brief runs.
    fn brief(self) -> &'static str {
        match self {
            Cycle::Micro => "micro",
            Cycle::Small => "small",
            Cycle::Standard => "start",
        }
    }
}

/// A refusal: its cause word, the fields that name what it acted on, and
/// the exit status the verb ends with (1 for an item to refile, 2 for a
/// usage or environment failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub cause: String,
    pub fields: Vec<(String, String)>,
    pub exit: i32,
    /// The arm's own stderr lines, relayed after the refusal.
    pub notes: Vec<String>,
}

impl Refused {
    fn new(cause: &str, fields: &[(&str, &str)], exit: i32) -> Refused {
        Refused {
            cause: cause.to_owned(),
            fields: fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            exit,
            notes: Vec::new(),
        }
    }

    /// The keyed line a reader of the refusal reads.
    pub fn line(&self) -> String {
        let mut line = format!("orch-runtime: tier cause={}", self.cause);
        for (field, value) in &self.fields {
            line.push_str(&format!(" {field}={value}"));
        }
        line
    }
}

/// The arm's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub cycle: Cycle,
    /// The deciding input's cause and its detail.
    pub cause: String,
    pub delta: Option<u64>,
    /// The arm's stderr lines other than its class line.
    pub notes: Vec<String>,
}

/// What the arm is asked over.
#[derive(Debug, Default)]
pub struct ArmInput<'a> {
    pub production: Option<u64>,
    pub body: Option<&'a Path>,
    pub floors: &'a [&'a str],
    pub paths: &'a [String],
    pub range: Option<&'a ScopeRange>,
    pub repo: Option<&'a Path>,
}

/// The arm beside the configured change-scope path reader.
pub fn arm_cli(scope_paths_cli: &Path) -> PathBuf {
    scope_paths_cli
        .parent()
        .map(|dir| dir.join("change-scope"))
        .unwrap_or_else(|| PathBuf::from("change-scope"))
}

/// One run of the arm at `cli` over `input`.
#[allow(
    clippy::disallowed_methods,
    reason = "the cycle's classification through change-scope's launch arm, the one runner"
)]
pub fn classify(cli: &Path, input: &ArmInput) -> Result<Classified, Refused> {
    let cli_text = cli.display().to_string();
    if !cli.is_file() {
        return Err(Refused::new(
            "dependency-absent",
            &[("skill", "change-scope"), ("path", &cli_text)],
            2,
        ));
    }
    let mut args: Vec<String> = vec!["launch".to_owned()];
    let mut flag = |name: &str, value: String| {
        args.push(name.to_owned());
        args.push(value);
    };
    if let Some(n) = input.production {
        flag("--production", n.to_string());
    }
    if let Some(body) = input.body {
        flag("--body", body.display().to_string());
    }
    for floor in input.floors {
        flag("--floor", (*floor).to_owned());
    }
    for path in input.paths {
        flag("--path", path.clone());
    }
    if let Some(range) = input.range {
        flag("--base", range.base.clone());
        flag("--head", range.head.clone());
    }
    if let Some(repo) = input.repo {
        flag("--repo", repo.display().to_string());
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = host::run_tagged(TAG, "change-scope", cli, "launch", &argv, READ).map_err(|e| {
        Refused::new(
            "launch-arm-failed",
            &[("path", &cli_text), ("cause", &e.to_string())],
            2,
        )
    })?;
    let stderr = host::stderr_text(&out);
    let class_line = stderr.lines().rev().find_map(|l| l.strip_prefix("class: "));
    let notes: Vec<String> = stderr
        .lines()
        .filter(|l| !l.starts_with("class: ") && !l.is_empty())
        .map(str::to_owned)
        .collect();
    match out.status.code() {
        Some(0) => {}
        Some(2) => return Err(wiring_refusal(&stderr, &cli_text, notes)),
        code => {
            let exit = code.map_or_else(|| "signal".to_owned(), |c| c.to_string());
            let mut refused = Refused::new("launch-arm-failed", &[("exit", &exit)], 2);
            refused.notes = notes;
            return Err(refused);
        }
    }
    let unreadable = |notes: Vec<String>| {
        let mut refused = Refused::new("class-unreadable", &[], 2);
        refused.notes = notes;
        refused
    };
    let stdout = host::stdout_text(&out);
    let named = stdout.trim().strip_prefix("change_class=");
    let Some((class, delta, cause)) = class_line.and_then(parse_class_line) else {
        return Err(unreadable(notes));
    };
    let cycle = match (Cycle::parse(&class), named) {
        (Some(cycle), Some(word)) if word == class => cycle,
        _ => return Err(unreadable(notes)),
    };
    Ok(Classified {
        cycle,
        cause,
        delta,
        notes,
    })
}

/// `class=C measured=M delta=N|- cause=CAUSE[ DETAIL]` as its class, delta
/// and cause.
fn parse_class_line(line: &str) -> Option<(String, Option<u64>, String)> {
    let rest = line.strip_prefix("class=")?;
    let (class, rest) = rest.split_once(" measured=")?;
    let (_, rest) = rest.split_once(" delta=")?;
    let (delta, cause) = rest.split_once(" cause=")?;
    let delta = match delta {
        "-" => None,
        n => Some(n.parse().ok()?),
    };
    Some((class.to_owned(), delta, cause.to_owned()))
}

/// The arm's wiring error as the verb's refusal: an older change-scope that
/// has no launch arm refuses the arm's own word.
fn wiring_refusal(stderr: &str, cli: &str, notes: Vec<String>) -> Refused {
    let fields = stderr
        .lines()
        .find_map(|l| l.strip_prefix("wiring-error: "))
        .unwrap_or("cause=launch-arm-unreadable");
    let mut words = fields.split(' ');
    let cause = words
        .next()
        .and_then(|w| w.strip_prefix("cause="))
        .unwrap_or("launch-arm-unreadable");
    let rest: Vec<(String, String)> = words
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let mut refused = if cause == "unknown-argument"
        && rest.iter().any(|(k, v)| k == "argument" && v == "launch")
    {
        Refused::new("launch-arm-absent", &[("path", cli)], 2)
    } else {
        Refused {
            cause: cause.to_owned(),
            fields: rest,
            exit: 2,
            notes: Vec::new(),
        }
    };
    refused.notes = notes;
    refused
}

/// The verb's flags.
#[derive(Debug, clap::Args)]
#[command(
    after_help = "For pull request delivery, an otherwise micro launch uses small when the selector \
                  and CI context hold the publication gate. The gate uses the effective settings for \
                  --repo and its locally known remote base. If the remote base is unavailable, \
                  gate-source=checkout names the fallback. \
                  With --no-private-env, the validation keys come from the caller environment. \
                  A range measurement without an estimate, body or brief keeps its measured tier."
)]
#[command(group(
    clap::ArgGroup::new("input")
        .required(true)
        .multiple(true)
        .args(["production", "body", "floor", "base"])
))]
pub struct Args {
    /// The launch estimate of the item's added production lines.
    #[arg(long)]
    production: Option<u64>,
    /// The item's body: its Location lines, which name paths, and its
    /// Expected delta, which floors the estimate.
    #[arg(long)]
    body: Option<PathBuf>,
    /// The brief the launch will be given, where it is written: the paths it
    /// names join the touched set.
    #[arg(long)]
    brief: Option<PathBuf>,
    /// A class the item already holds.
    #[arg(long)]
    floor: Option<String>,
    /// The base of the item's range.
    #[arg(long, requires = "head")]
    base: Option<String>,
    /// The head of the item's range.
    #[arg(long, requires = "base")]
    head: Option<String>,
    /// The judged checkout.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// Read only the body, as an item about to be filed: exit 0 with no
    /// stdout line where the launch reads its Location and Expected delta,
    /// else exit 1 with `cause=location-unread` for a Location line naming
    /// no path, or `cause=invalid-delta` and the arm's warning for a delta
    /// it reads as no delta. A body with no Location line passes.
    #[arg(
        long,
        requires = "body",
        conflicts_with_all = ["production", "brief", "floor", "base"]
    )]
    filing: bool,
}

/// The verb run: the line on stdout, none under `--filing`, and the arm's
/// notes on stderr at exit 0, else the keyed refusal and the notes on stderr
/// at the refusal's exit.
pub fn run(scope_paths_cli: &Path, args: &Args, flags: &Flags) -> i32 {
    use std::io::Write;
    let answered = match (&args.body, args.filing) {
        (Some(body), true) => {
            filing(scope_paths_cli, body).map(|classified| (None, classified.notes))
        }
        _ => {
            let request = Request {
                production: args.production,
                body: args.body.clone(),
                brief: args.brief.clone(),
                floor: args.floor.clone(),
                range: args
                    .base
                    .clone()
                    .zip(args.head.clone())
                    .map(|(base, head)| ScopeRange { base, head }),
                repo: args.repo.clone(),
            };
            launch_tier(scope_paths_cli, &request, flags)
                .map(|answer| (Some(answer.line()), answer.classified.notes))
        }
    };
    let mut err = std::io::stderr().lock();
    match answered {
        Ok((line, notes)) => {
            for note in &notes {
                let _ = writeln!(err, "{note}");
            }
            if let Some(line) = line {
                let _ = writeln!(std::io::stdout().lock(), "{line}");
            }
            0
        }
        Err(refused) => {
            let _ = writeln!(err, "{}", refused.line());
            for note in &refused.notes {
                let _ = writeln!(err, "{note}");
            }
            refused.exit
        }
    }
}

/// What the verb is asked over.
#[derive(Debug, Default)]
pub struct Request {
    pub production: Option<u64>,
    pub body: Option<PathBuf>,
    pub brief: Option<PathBuf>,
    pub floor: Option<String>,
    pub range: Option<ScopeRange>,
    pub repo: PathBuf,
}

/// The verb's answer: the line a launch brief carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub classified: Classified,
    /// The launch estimate as given, before the delta floors it.
    pub estimate: Option<u64>,
    /// The distinct paths the body and the brief name and the range changes.
    pub paths: usize,
}

impl Answer {
    /// `tier=CLASS brief=VERB cause=CAUSE[ DETAIL] estimate=N|- delta=N|-
    /// paths=N`, which the launch reads from the brief.
    pub fn line(&self) -> String {
        let count = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
        let c = &self.classified;
        format!(
            "tier={} brief={} cause={} estimate={} delta={} paths={}",
            c.cycle.word(),
            c.cycle.brief(),
            c.cause,
            count(self.estimate),
            count(c.delta),
            self.paths
        )
    }
}

fn read(path: &Path, cause: &str) -> Result<String, Refused> {
    std::fs::read_to_string(path).map_err(|e| {
        Refused::new(
            cause,
            &[
                ("path", &path.display().to_string()),
                ("error", &e.kind().to_string().replace(' ', "-")),
            ],
            2,
        )
    })
}

/// The line change-scope's launch arm prints, per its header, for an
/// Expected delta it reads as no delta.
fn invalid_delta(note: &str) -> bool {
    let mut words = note.split(' ');
    words.next() == Some("launch-warning:") && words.next() == Some("cause=invalid-delta")
}

/// The `tier --filing` read: what the launch's read of `body` refuses or
/// drops, answered before the item is filed. A Location line naming no path
/// refuses `location-unread`, as [`tier`] does, and an Expected delta the
/// arm reads as no delta refuses `invalid-delta`, with the arm's warning,
/// which names the accepted form, as its note. A body with no Location line
/// passes: a container or a research item is filed before any path is
/// placed, and [`tier`]'s `no-location` refusal routes one that launches.
fn filing(scope_paths_cli: &Path, body: &Path) -> Result<Classified, Refused> {
    let text = read(body, "body-unreadable")?;
    let unread = |cause: &str| Refused::new(cause, &[], 1);
    admission::touched(None, Some(&text), None, &[], &[]).map_err(|_| unread("location-unread"))?;
    let classified = classify(
        &arm_cli(scope_paths_cli),
        &ArmInput {
            body: Some(body),
            ..ArmInput::default()
        },
    )?;
    if classified.notes.iter().any(|note| invalid_delta(note)) {
        let mut refused = unread("invalid-delta");
        refused.notes = classified.notes;
        return Err(refused);
    }
    Ok(classified)
}

/// The `tier` verb: a body with no Location line, or one whose Location
/// names no path, goes back to filing for a per-subsystem split; else the
/// arm beside `scope_paths_cli` classifies the estimate, the body, the floor,
/// the range and the touched set the body and the brief name, and the range's
/// changed paths, read through `scope_paths_cli`, join the count.
pub fn tier(scope_paths_cli: &Path, r: &Request) -> Result<Answer, Refused> {
    let refile = |cause: &str| Refused::new(cause, &[("route", "per-subsystem-split")], 1);
    let body = r
        .body
        .as_deref()
        .map(|path| read(path, "body-unreadable"))
        .transpose()?;
    if let Some(text) = &body
        && !text.split('\n').any(admission::is_location_line)
    {
        return Err(refile("no-location"));
    }
    let brief = r
        .brief
        .as_deref()
        .map(|path| read(path, "brief-unreadable"))
        .transpose()?;
    let touched = admission::touched(Some(&r.repo), body.as_deref(), brief.as_deref(), &[], &[])
        .map_err(|_| refile("location-unread"))?;
    let floors: Vec<&str> = r.floor.as_deref().into_iter().collect();
    let classified = classify(
        &arm_cli(scope_paths_cli),
        &ArmInput {
            production: r.production,
            body: r.body.as_deref(),
            floors: &floors,
            paths: &touched,
            range: r.range.as_ref(),
            repo: Some(&r.repo),
        },
    )?;
    let range_paths = match &r.range {
        Some(range) => admission::read_range_paths(scope_paths_cli, &r.repo, range)
            .map_err(|cause| Refused::new("range-paths-unreadable", &[("detail", &cause)], 2))?,
        None => Vec::new(),
    };
    let counted = admission::touched(
        Some(&r.repo),
        body.as_deref(),
        brief.as_deref(),
        &range_paths,
        &[],
    )
    .map_err(|_| refile("location-unread"))?;
    Ok(Answer {
        classified,
        estimate: r.production,
        paths: counted.len(),
    })
}

fn launch_tier(scope_paths_cli: &Path, r: &Request, flags: &Flags) -> Result<Answer, Refused> {
    let mut answer = tier(scope_paths_cli, r)?;
    // Micro's publication precheck also calls this verb to measure a range.
    let range_only =
        r.range.is_some() && r.production.is_none() && r.body.is_none() && r.brief.is_none();
    if range_only || answer.classified.cycle != Cycle::Micro {
        return Ok(answer);
    }
    let (gated, source) = launch_gate(scope_paths_cli, &r.repo, flags).map_err(|mut refused| {
        refused.notes = std::mem::take(&mut answer.classified.notes);
        refused
    })?;
    if gated {
        answer.classified.cycle = Cycle::Small;
        answer.classified.cause = "selector-publication-gate".to_owned();
    }
    if let Some(source) = source {
        answer.classified.cause.push_str(" gate-source=");
        answer.classified.cause.push_str(source);
    }
    Ok(answer)
}

fn launch_gate(
    scope_paths_cli: &Path,
    repo: &Path,
    flags: &Flags,
) -> Result<(bool, Option<&'static str>), Refused> {
    let unread =
        |cause, error: crate::Error| Refused::new(cause, &[("detail", &error.to_string())], 2);
    let settings = validate::entry::resolve_at(repo, flags)
        .map_err(|error| unread("validation-settings-unreadable", error))?;
    match settings.validate.delivery() {
        Ok(Delivery::PushBase) => return Ok((false, None)),
        Ok(Delivery::Pr) => {}
        Err(error) => return Err(unread("validation-settings-unreadable", error)),
    }
    let checkout = || Declaration::of(&settings.validate).gates_publication();
    if !settings.private_env {
        return Ok((checkout(), None));
    }
    let Some(base) = remote_base(scope_paths_cli, &settings)
        .map_err(|error| unread("base-settings-unreadable", error))?
    else {
        return Ok((checkout(), Some("checkout")));
    };
    let project = &settings.roots.project;
    let gate = validate::publication_judgement(&settings, project, &base)
        .and_then(|judged| judged.gate(&settings, project, &base))
        .map_err(|error| unread("base-settings-unreadable", error))?;
    Ok((gate != Gate::Open, Some("remote-base")))
}

/// The branch the worktree starts from, as the local tracking refs last read it.
#[allow(
    clippy::disallowed_methods,
    reason = "the launch reads the existing offline base resolver through the one runner"
)]
fn remote_base(scope_paths_cli: &Path, settings: &Settings) -> crate::Result<Option<String>> {
    const BASE_BRANCH: &str = "WORKTREE_DEFAULT_BRANCH";
    let project = &settings.roots.project;
    let sibling = arm_cli(scope_paths_cli).with_file_name("../../orch/scripts/resolve-base-branch");
    let resolver = if sibling.is_file() {
        sibling
    } else {
        crate::watch::overseer::scripts_dir(project).join("resolve-base-branch")
    };
    if !resolver.is_file() {
        return Ok(None);
    }
    let keys = shared_settings::Keys {
        read: &[&[BASE_BRANCH]],
        load: &[],
    };
    let environment = std::env::vars_os().collect::<Vec<_>>();
    let values = shared_settings::layered(project, &environment, settings.private_env, &keys)?;
    let configured = OsStr::new(values.get(BASE_BRANCH).unwrap_or_default());
    let command = host::run_tagged_in(
        TAG,
        "resolve-base-branch",
        &resolver,
        "launch-base",
        &[&project.display().to_string()],
        host::Place {
            cwd: None,
            env: &[(BASE_BRANCH, configured)],
        },
        READ,
    )?;
    let branch = host::stdout_text(&command);
    if !command.status.success() || branch.trim().is_empty() {
        return Ok(None);
    }
    let reference = format!("refs/remotes/origin/{}", branch.trim());
    validate::git(
        project,
        "launch-base-ref",
        &["show-ref", "--verify", "--hash", "--", &reference],
        &mut String::new(),
    )
    .map(|answer| answer.map(|sha| sha.trim_end().to_owned()))
}

/// Whether a merged change's class is wider than the cycle it launched at,
/// read through the arm over both as floors: the arm answers the wider of
/// them, and a class it refuses as a floor is narrower than every cycle.
/// `None` where the arm could not answer.
pub fn escaped(cli: &Path, cycle: &str, class: &str, repo: &Path) -> Option<bool> {
    let tier = Cycle::parse(cycle)?;
    match classify(
        cli,
        &ArmInput {
            floors: &[cycle, class],
            repo: Some(repo),
            ..ArmInput::default()
        },
    ) {
        Ok(classified) => Some(classified.cycle != tier),
        Err(refused)
            if refused.cause == "invalid-floor"
                && refused
                    .fields
                    .iter()
                    .any(|(k, v)| k == "floor" && v == class) =>
        {
            Some(false)
        }
        Err(_) => None,
    }
}
