//! A check report as a reader gets it: the [`Page`] the CLI draws an
//! explicit check from, and the bounded plain text the session hook prints,
//! which is spelled off that page.

use std::fmt;

use super::*;

/// Both report views use the same instruction for the main project's owner.
const NOT_FROM_HERE: &str = "(the main checkout's project: its refresh owner runs this there)";

/// How much of a report a reader asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    /// What a person must act on or know. Settling items appear in the
    /// outcome count, and the session report shows one example per section.
    Default,
    /// Every line, each with its technical detail.
    Verbose,
}

/// A duration as the shortest honest spelling: "3m", "5h", "2d".
pub(super) fn age_word(secs: u64) -> String {
    match secs {
        s if s < 120 => "moments".to_owned(),
        s if s < 7200 => format!("{}m", s / 60),
        s if s < 172_800 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

fn next_action(report: &CheckReport) -> Option<Sentence> {
    let mut global = false;
    let mut project = false;
    let mut pull = false;
    for remedy in report
        .sections
        .iter()
        .flat_map(|section| &section.lines)
        .filter_map(|line| line.remedy.as_ref())
    {
        if let Remedy::Refresh { global: is_global } = remedy {
            global |= *is_global;
            project |= !*is_global;
        }
        pull |= *remedy == Remedy::Pull;
    }
    let command =
        |global| match Remedy::render_refresh_action(global, report.project_target.as_ref()) {
            Some(Fix::Here(command) | Fix::Elsewhere(command)) => Some(format!("{command} --yes")),
            None => None,
        };
    // A project refresh rewrites the install record, and git then refuses
    // the pull another line names, since that pull changes the same file.
    // So the pull leads, and the check after it names the refresh wherever
    // a package still reads behind.
    let project_command = || match pull {
        true => match Remedy::Pull.render(report.project_target.as_ref()) {
            Some(Fix::Here(command) | Fix::Elsewhere(command)) => Some(command),
            None => None,
        },
        false => command(false),
    };
    project |= pull;
    // The main checkout's refresh belongs to its refresh owner, run there.
    let checkout = match report.project_target {
        Some(ProjectTarget::MainCheckout(_)) => " from the main checkout, as its refresh owner,",
        Some(ProjectTarget::Worktree(_)) | None => " in this checkout",
    };
    let next = Sentence::default().prose("Next: ");
    Some(match (global, project) {
        (false, false) => return None,
        (true, false) => next
            .command("kendex check --global")
            .prose(" to list global packages; ")
            .command(&command(true)?)
            .prose(" to refresh them."),
        (false, true) => next
            .command(&project_command()?)
            .prose(checkout)
            .prose(match pull {
                true => " to bring origin's install record, then check again.",
                false => " to refresh project packages.",
            }),
        (true, true) => next
            .command("kendex check --global")
            .prose(" to list global packages; ")
            .command(&command(true)?)
            .prose(" for global packages; ")
            .command(&project_command()?)
            .prose(checkout)
            .prose(match pull {
                true => " for project packages, then check again.",
                false => " for project packages.",
            }),
    })
}

/// The items, evaluation age and next step for the explicit check and the
/// session hook's bounded report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub sections: Vec<PageSection>,
    /// `(oldest package evaluation: 5m ago)`, where anything was evaluated.
    pub age: Option<String>,
    /// The refresh a reader runs next, or the pull from origin that has
    /// to come before it where a line names one.
    pub next: Option<Sentence>,
}

impl CheckReport {
    /// The outcome counts settling items even when their rows are hidden.
    pub fn settling_summary(&self) -> Option<String> {
        let count = self
            .sections
            .iter()
            .flat_map(|section| &section.lines)
            .filter(|line| line.class == Class::Settling)
            .count();
        (count > 0).then(|| {
            let noun = if count == 1 { "item" } else { "items" };
            format!("{count} {noun} will be evaluated during the next refresh")
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSection {
    pub title: String,
    pub items: Vec<PageItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageItem {
    pub class: Class,
    pub text: Sentence,
    pub fix: Option<PageFix>,
    /// The line's technical cause, under [`Verbosity::Verbose`] only.
    pub detail: Option<String>,
}

/// The remedy an item offers, as a reader acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageFix {
    /// A remedy that only prints is what to see next, never the fix.
    pub mutates: bool,
    pub fix: Fix,
}

impl PageFix {
    /// `fix: <command>` or `see: <command>`: the part a reader copies, which
    /// no rendering may break.
    pub fn command_line(&self) -> String {
        let word = match self.mutates {
            true => "fix",
            false => "see",
        };
        match &self.fix {
            Fix::Here(command) | Fix::Elsewhere(command) => format!("{word}: {command}"),
        }
    }

    /// Why a fix this session cannot type will not run here. It is still
    /// the fix.
    pub fn remark(&self) -> Option<&'static str> {
        match self.fix {
            Fix::Here(_) => None,
            Fix::Elsewhere(_) => Some(NOT_FROM_HERE),
        }
    }
}

impl fmt::Display for PageFix {
    /// The command line, then the remark where there is one.
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.remark() {
            Some(remark) => write!(out, "{} {remark}", self.command_line()),
            None => out.write_str(&self.command_line()),
        }
    }
}

impl PageItem {
    /// The item's plain line, without the indent that makes it detail of
    /// its section.
    pub fn line(&self) -> String {
        match &self.fix {
            Some(fix) => format!("{} — {fix}", self.text),
            None => self.text.to_string(),
        }
    }
}

pub fn page(report: &CheckReport, verbosity: Verbosity) -> Page {
    let verbose = verbosity == Verbosity::Verbose;
    let sections: Vec<PageSection> = report
        .sections
        .iter()
        .map(|section| PageSection {
            title: section.title.clone(),
            items: section
                .lines
                .iter()
                .filter(|line| verbose || line.class != Class::Settling)
                .map(|line| PageItem {
                    class: line.class,
                    text: line.text.clone(),
                    fix: line.remedy.as_ref().and_then(|remedy| {
                        Remedy::render(remedy, report.project_target.as_ref()).map(|fix| PageFix {
                            mutates: remedy.mutates(),
                            fix,
                        })
                    }),
                    detail: line.detail.clone().filter(|_| verbose),
                })
                .collect(),
        })
        .filter(|section| !section.items.is_empty())
        .collect();
    // A report with hidden settling rows still has an evaluation age.
    if sections.is_empty()
        && report
            .sections
            .iter()
            .all(|section| section.lines.is_empty())
    {
        return Page {
            sections,
            age: None,
            next: None,
        };
    }
    Page {
        sections,
        age: report
            .snapshot_age_secs
            .map(|age| format!("(oldest package evaluation: {} ago)", age_word(age))),
        next: next_action(report),
    }
}

/// One line saying how the check ended.
fn outcome(page: &Page, settling: Option<String>) -> String {
    let items = || page.sections.iter().flat_map(|section| &section.items);
    let count = |class: &[Class]| items().filter(|item| class.contains(&item.class)).count();
    let items_word = |n: usize| match n {
        1 => "1 item".to_owned(),
        n => format!("{n} items"),
    };
    let attention = count(&[Class::Drift, Class::Unevaluated]);
    let unknown = count(&[Class::Unknown]);
    let notices = count(&[Class::Notice]);
    let mut said = Vec::new();
    if attention > 0 {
        let verb = match attention {
            1 => "needs",
            _ => "need",
        };
        said.push(format!("{} {verb} attention", items_word(attention)));
    }
    if unknown > 0 {
        said.push(format!("kendex could not check {}", items_word(unknown)));
    }
    said.extend(settling);
    if notices > 0 {
        let settings = page
            .sections
            .iter()
            .any(|section| section.title == SETTINGS_SECTION);
        let verb = match (notices, settings) {
            (1, false) => "has a command notice",
            (1, true) => "has a notice",
            (_, false) => "have command notices",
            (_, true) => "have notices",
        };
        said.push(format!("{} {verb}", items_word(notices)));
    }
    let said = said.join("; ");
    let mut said = said.chars();
    match said.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), said.as_str()),
        None => String::new(),
    }
}

/// The bounded plain-text rendering for the session-start hook. Empty when
/// nothing is left to show. By default each visible section has a title,
/// count and one example. The outcome counts settling items and the next
/// step appears where a line offers a refresh.
/// [`Verbosity::Verbose`] lists every item with its
/// technical detail. Every budget counts its own overflow line, and no line
/// is cut mid-way: command arguments remain complete.
pub fn render_plain(report: &CheckReport, verbosity: Verbosity) -> String {
    // An agent reads this report, and a repository effect runs package
    // code in a checkout only once a person on this machine said so
    // (docs/architecture/repo-effects.md): the take-over is named here
    // without the permission the person-facing check carries.
    let mut report = report.clone();
    for line in report
        .sections
        .iter_mut()
        .flat_map(|section| section.lines.iter_mut())
    {
        if let Some(Remedy::ReplaceUnmanaged {
            allow_repo_effects, ..
        }) = &mut line.remedy
        {
            *allow_repo_effects = false;
        }
    }
    let page = page(&report, verbosity);
    let settling = report.settling_summary();
    if page.sections.is_empty() && settling.is_none() {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::new();
    for (at, section) in page.sections.iter().enumerate() {
        if at > 0 {
            lines.push(String::new());
        }
        lines.push(format!("{}: {}", section.title, section.items.len()));
        // By default one example and the count of the rest; verbose lists
        // up to the section budget, the overflow line spending one of its
        // slots.
        let shown_count = match verbosity {
            Verbosity::Default => section.items.len().min(1),
            Verbosity::Verbose if section.items.len() > SECTION_ITEMS => SECTION_ITEMS - 1,
            Verbosity::Verbose => section.items.len(),
        };
        for item in &section.items[..shown_count] {
            lines.push(format!("  {}", item.line()));
            lines.extend(item.detail.iter().map(|detail| format!("    {detail}")));
        }
        if shown_count < section.items.len() {
            lines.push(format!(
                "  … {} more — see: kendex check",
                section.items.len() - shown_count
            ));
        }
    }
    lines.extend(page.age.clone());
    let tail: Vec<String> = std::iter::once(outcome(&page, settling))
        .chain(page.next.map(|next| next.to_string()))
        .collect();

    // Whole-report budgets, overflow line counted inside them: drop whole
    // lines from the end until the truncation line itself fits.
    let total = lines.len();
    let mut kept = lines.len();
    loop {
        let truncated = kept < total;
        let shown_lines = match truncated {
            true => kept.saturating_sub(1),
            false => kept,
        };
        let mut out: Vec<&str> = lines[..shown_lines].iter().map(String::as_str).collect();
        let note;
        if truncated {
            note = format!(
                "… report truncated ({} more line(s)) — see: kendex check",
                total - shown_lines
            );
            out.push(&note);
        }
        out.extend(tail.iter().map(String::as_str));
        let text = out.join("\n");
        if out.len() <= REPORT_LINES && text.len() <= REPORT_BYTES {
            return text + "\n";
        }
        if kept == 0 {
            return String::new();
        }
        kept -= 1;
    }
}
