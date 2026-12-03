//! The disclosure a repo-mutating package gets, and the separate yes that
//! applies it.
//!
//! Not before anything is written. The package's own files land first — they
//! go where kendex manages, and removing the package undoes them — and what
//! stays pending is the repository effect: the thing that changes what
//! happens on every commit, for everyone who commits here, and that trashing
//! the package's files does not undo. Undoing it is the package's declared
//! uninstaller, which `undo` runs when the package leaves.
//!
//! Separate on purpose. The write consent is a question about files landing
//! in tool folders, and it never asked about any of that. Declining the effect
//! still installs the package: the person keeps the scripts and arms them
//! later.
//!
//! The yes is spent where it is given. Nothing here writes it down as a
//! standing consent, so no later run inherits it: `kendex refresh` repairs
//! the files a package installs and arms nothing on its own, and a
//! repository is armed by the invocation that says so — this one, `kendex
//! guard install`, or a yes a writing verb asks for at a terminal. A
//! refresh does not run an installer unasked even where kendex's own record
//! says this repository was armed before, for two reasons. The yes was
//! given against the disclosure as it read that day, its declared writes
//! and its summary, and a package's next version can declare more — a hook
//! lane the armed shims do not carry — so running its installer again on
//! the strength of that yes applies an effect nobody was shown. And the
//! installer a refresh would run is code that arrived with the fetch the
//! same refresh made: running it unasked is running a checkout's script on
//! the checkout's own say-so. What a refresh owes an armed repository
//! instead is to say so when the package reports its effect no longer
//! standing — one reading, `kendex_core::repo_effects::lapsed`, which
//! `kendex verify` fails on — and to name `kendex guard install`, which is
//! the person saying yes again to the disclosure as it now reads.
//!
//! A writing verb asks that yes in two places: the commit offer's setup of
//! a package holding the commit, and the setup a linked work tree is
//! offered where its main checkout has it. Each prints this same
//! disclosure before it asks.
//!
//! Every value a package declared goes out through the `ui` seam, which
//! escapes it. This block is read immediately before a consent prompt, and
//! it is catalog-controlled text: a summary carrying an escape sequence
//! repaints the lines above it, and one carrying a newline forges the shape
//! of the block itself. What is being consented to has to be what is on the
//! screen.
//!
//! What a package's installer prints when it runs is not part of that
//! block: [`apply`] relays it after the consent, each stream on the
//! channel it was written to. Its summary is what a caller pipes for, so
//! that one goes out byte for byte; its stderr is read by a person and
//! goes out escaped like any other line.

use std::io::IsTerminal;

use kendex_core::engine::EngineReport;
use kendex_core::env::Env;
use kendex_core::model::Scope;
use kendex_core::repo_effects::{DeclaredEffects, Disclosure, Spoken};

use super::{CliResult, answer, fail_refusal, scope_label};
use crate::ui::{self, Span, Status};

mod disclose;
pub use disclose::{disclose, print_disclosure};

/// Name every package kendex recorded arming in this scope whose effect
/// the package no longer stands behind, and how many lines that took.
///
/// One wording for both verbs that say it: `verify`, which fails on the
/// count, and `refresh`, which names the state after it wrote. The remedy
/// is the verb as data, never a line to paste, and it is the one that
/// re-arms THIS package: `kendex guard install` runs commit-guards'
/// installer and nothing else's, so any other package is sent to the
/// doors that apply its own repository changes again. Only a package the
/// check said is not in force gets it. A lapse nothing measured has no
/// re-arm verb that clears it — an installer run over a declaration that
/// will not read leaves it unread, and a removal refuses over the same
/// declaration — so that row ends at the verdict and the reason under it
/// is the way out. The package's own words follow as detail: they are the
/// remediation text a person acts on.
///
/// A read that could not be made counts as one line. A verb that reports
/// nothing lapsed has to have looked, so a scope whose record or
/// declarations would not read is named rather than passed over.
///
/// `names` narrows to the packages a verb was asked about; empty is all.
pub fn say_lapsed(env: &Env, scope: &Scope, names: &[String]) -> usize {
    let lapsed = match kendex_core::repo_effects::lapsed(env, scope) {
        Ok(lapsed) => lapsed,
        Err(error) => {
            fail_refusal(
                &format!("! {}: repository setup not checked: ", scope_label(scope)),
                &error,
            );
            return 1;
        }
    };
    let mut named = 0;
    for package in lapsed
        .iter()
        .filter(|package| names.is_empty() || names.contains(&package.name))
    {
        let row = match package.lapse {
            kendex_core::repo_effects::Lapse::NotInForce => {
                let remedy = match package.name == kendex_core::guard::SKILL {
                    true => "kendex guard install arms it again",
                    false => {
                        "applying its repository changes again arms it: the package's page in the app, or remove and add it with --allow-repo-effects"
                    }
                };
                format!(
                    "kendex armed it here and the package says its effect is not in force — {remedy}"
                )
            }
            kendex_core::repo_effects::Lapse::Unchecked => {
                "whether its effect is in force could not be checked".to_owned()
            }
        };
        ui::report::print(Status::Failed, |style| {
            style.report_row(
                Status::Failed,
                &[Span::Prose(&format!("setup {}: {row}", package.name))],
                "✗ ",
            )
        });
        for line in &package.said {
            ui::report::print(Status::Failed, |style| {
                style.report_detail(&[Span::Prose(line)], "  ! ")
            });
        }
        named += 1;
    }
    named
}

/// Ask about the disclosed effects and apply the ones that get a yes.
///
/// Asked after the files land, because the scripts an effect runs are the
/// ones this install just wrote. Declining leaves the package installed and
/// its effect unapplied, which is a state and not a failure: the person can
/// change it later with `kendex guard install`.
///
/// Only that. A second `add` of an installed package adds nothing to what
/// the scope carries, so it brings no effect to offer — naming `add` here
/// would send people to a command that does nothing and says nothing.
/// The repository-effects account and its separate yes, run so that what
/// the caller owes for what it already wrote happens whatever the answer.
///
/// The prompt comes after the write by design: the script an effect runs
/// is the one the install just put on disk. That puts a fallible call
/// between a write and the run's closing line, and a `?` there would
/// return to `main` with disk changed, no snapshot recorded and no ledger
/// said — leaving the next session-start check a stale snapshot for a
/// scope just written.
///
/// `finalize` runs on every path: a yes, a decline, a failure, and a
/// cancel. Only then does the error propagate, carrying the code the
/// prompt produced, so a cancel still ends the run and still exits 130.
pub fn disclose_and_finish(
    env: &Env,
    scope: &Scope,
    effects: &[DeclaredEffects],
    allowed: bool,
    finalize: impl FnOnce(),
) -> CliResult {
    let walked = disclose(env, scope, effects)
        .and_then(|shown_to_them| walkthrough(env, scope, &shown_to_them, allowed));
    finalize();
    walked
}

/// The configuration setup an `add` or `apply` with `--allow-repo-effects`
/// took between its write and its render, and the effects it left for the
/// action's walkthrough after the commit offer.
///
/// The flag already says yes to every effect the action brings, and the
/// configuration owner's setup decides which package renders the review
/// files. Taken before the render, that render runs through the owner the
/// setup leaves and the action's own commit offer carries its files,
/// whatever the previous owner's state; taken after the offer, those files
/// would land uncommitted. Each consent is spent once: the action's
/// walkthrough leaves out the package set up. With or without the flag it
/// leaves out the predecessors
/// [`kendex_core::bot_instructions::configuration_setup`] supersedes, so the
/// commit offer, which reads this batch, and the walkthrough name the same
/// setups.
#[derive(Default)]
pub struct SetUpFirst {
    /// The effects the action's walkthrough after the offer asks for.
    remaining: Vec<DeclaredEffects>,
    /// The package set up, and how its setup ended.
    ran: Vec<(String, super::commit_offer::SetUp)>,
    /// The setup that failed, held so the action still closes with its
    /// ledger and its registration before it reports the failure.
    failed: Option<Box<dyn std::error::Error>>,
}

impl SetUpFirst {
    /// The setup this action ran and how it ended, which the commit offer
    /// does not run again.
    pub fn ran(&self) -> &[(String, super::commit_offer::SetUp)] {
        &self.ran
    }

    /// The effects left for the action's own walkthrough.
    pub fn remaining(&self) -> &[DeclaredEffects] {
        &self.remaining
    }

    /// The held failure, for a caller that reports it itself.
    pub fn into_failed(self) -> Option<Box<dyn std::error::Error>> {
        self.failed
    }
}

/// Take the configuration setup of an `add` or `apply` run with
/// `--allow-repo-effects`:
/// [`kendex_core::bot_instructions::configuration_setup`]. Every other
/// verb, and either one without the flag, takes none here, and its
/// walkthrough still leaves the superseded predecessors out.
pub fn set_up_first(env: &Env, report: &EngineReport) -> SetUpFirst {
    let effects = &report.repo_effects;
    let setup = kendex_core::bot_instructions::configuration_setup(effects);
    let mut left_out: Vec<&str> = setup
        .iter()
        .flat_map(|setup| setup.superseded.iter().copied())
        .map(|effect| effect.name.as_str())
        .collect();
    let set_up = match setup {
        Some(setup) if super::commit_offer::walk() == super::commit_offer::Walk::Allowed => {
            setup.set_up
        }
        Some(_) | None => {
            return SetUpFirst {
                remaining: without(effects, &left_out),
                ..SetUpFirst::default()
            };
        }
    };
    left_out.push(&set_up.name);
    let remaining = without(effects, &left_out);
    let set_up = set_up.clone();
    let scope = &report.plan.scope;
    let walked = disclose(env, scope, std::slice::from_ref(&set_up))
        .and_then(|shown_to_them| walkthrough(env, scope, &shown_to_them, true));
    let (ended, failed) = match walked {
        Ok(()) => (super::commit_offer::SetUp::Finished, None),
        Err(error) => (super::commit_offer::SetUp::Failed, Some(error)),
    };
    SetUpFirst {
        remaining,
        ran: vec![(set_up.name, ended)],
        failed,
    }
}

/// `effects` less the packages named in `left_out`.
fn without(effects: &[DeclaredEffects], left_out: &[&str]) -> Vec<DeclaredEffects> {
    effects
        .iter()
        .filter(|effect| !left_out.contains(&effect.name.as_str()))
        .cloned()
        .collect()
}

/// An action's effects outcome: the walkthrough's, then a setup
/// [`set_up_first`] held. The walkthrough ran later and its error carries a
/// cancel's exit code, so it is the one returned; the held failure is said
/// beside it.
pub fn after_first(walked: CliResult, failed: Option<Box<dyn std::error::Error>>) -> CliResult {
    match (walked, failed) {
        (walked, None) => walked,
        (Ok(()), Some(failed)) => Err(failed),
        (Err(error), Some(failed)) => {
            fail_refusal("warning: ", failed.as_ref());
            Err(error)
        }
    }
}

pub fn walkthrough(
    env: &Env,
    scope: &Scope,
    shown_to_them: &[Disclosure],
    allowed: bool,
) -> CliResult {
    if confirm(shown_to_them, allowed)? {
        for disclosure in shown_to_them {
            apply(env, scope, &disclosure.declared)?;
        }
        return Ok(());
    }
    for disclosure in shown_to_them {
        ui::report::notice(&format!(
            "{}: installed; its repository changes were not made",
            disclosure.name
        ));
    }
    Ok(())
}

/// Who gives a repository effect its yes.
#[derive(Clone, Copy)]
pub enum Yes {
    /// The run said it out loud with `--allow-repo-effects`.
    Given,
    /// A person at a terminal is asked.
    Ask,
    /// Nobody is there to ask, which is a no: a scripted install or a CI
    /// run must never arm a repository's hooks because nobody was there to
    /// decline.
    Nobody,
}

/// The one rule for every repository effect's yes: the run's own say-so
/// wins, a person at the prompt is asked, and nobody there is a no.
pub fn yes(allowed: bool, person: bool) -> Yes {
    match (allowed, person) {
        (true, _) => Yes::Given,
        (false, true) => Yes::Ask,
        (false, false) => Yes::Nobody,
    }
}

/// Ask, once, for every pending package at once.
pub fn confirm(pending: &[Disclosure], allowed: bool) -> Result<bool, Box<dyn std::error::Error>> {
    if pending.is_empty() {
        return Ok(false);
    }
    match yes(allowed, std::io::stdin().is_terminal()) {
        Yes::Given => return Ok(true),
        Yes::Nobody => {
            ui::report::notice(
                "repository changes not made: no terminal to ask at — pass --allow-repo-effects to say yes here",
            );
            return Ok(false);
        }
        Yes::Ask => {}
    }
    let question = match pending.len() {
        1 => format!("make {}'s repository changes?", pending[0].name),
        n => format!("make the repository changes of {n} packages?"),
    };
    // The shared consent, not a write of our own: it draws whatever block
    // is still open before it asks, so the question cannot reach the
    // reader ahead of the disclosure it is about.
    // Handed on as it came back, never as its text: a cancel is an
    // io::Error whose kind main reads to exit 130, and a String would
    // leave it looking like any other failure.
    Ok(crate::ui::consent(&question)?)
}

/// Run one package's installer, here and now, and relay what it said.
///
/// Each of the package's streams goes out on the channel it was written
/// to: its summary is what a caller pipes for, so that one is relayed byte
/// for byte rather than escaped like a line of kendex's own.
/// The consent that let this run was given against the disclosure above,
/// which is escaped; this is the program the person said yes to talking.
/// A package with nothing to run is a state to name, not a failure.
pub fn apply(env: &Env, scope: &Scope, declared: &DeclaredEffects) -> CliResult {
    match kendex_core::repo_effects::setup::apply(env, scope, declared) {
        Ok(report) => {
            relay(&report);
            Ok(())
        }
        Err(error @ kendex_core::repo_effects::ArmError::NothingToRun { .. }) => {
            ui::report::notice(&error.to_string());
            Ok(())
        }
        Err(error) => {
            if let Some(report) = error.report() {
                relay(report);
            }
            Err(error.to_string().into())
        }
    }
}

/// Offer the setup a linked work tree lacks where its main checkout has
/// it, and run it on a yes. `true` where it ran.
///
/// The one step that keeps such a work tree from staying not set up
/// without anyone deciding it. The record stays per work tree, so the
/// answer is asked here rather than read off the main checkout's, against
/// the same disclosure every other yes is given against. A run with
/// nobody to ask leaves the skip line said above it as the account.
pub fn set_up_beside_main(
    env: &Env,
    scope: &Scope,
    skipped: &kendex_core::bot_instructions::Skipped,
) -> Result<bool, Box<dyn std::error::Error>> {
    if skipped.set_up_in.is_none() || !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    let shown = disclose(env, scope, std::slice::from_ref(&skipped.declared))?;
    let [disclosure] = shown.as_slice() else {
        return Ok(false);
    };
    if !crate::ui::consent(&format!(
        "set {} up in this work tree too?",
        disclosure.name
    ))? {
        return Ok(false);
    }
    apply(env, scope, &disclosure.declared)?;
    Ok(true)
}

/// The package's two streams, each on the channel it was written to. Its
/// stdout goes through the door that escapes nothing: those bytes are the
/// program's answer, and a caller piping them is reading for what the
/// program said rather than for a line kendex composed. Its stderr is read
/// by a person, so it goes out as a line like any other.
fn relay(report: &kendex_core::guard::GuardReport) {
    for line in &report.stderr {
        ui::report::notice(line);
    }
    for line in &report.stdout {
        answer(line);
    }
}

/// Run the uninstaller of every package this plan takes away, before the
/// plan takes it, and say what ran.
///
/// The loop and its wording are core's, because the window owes the same
/// account. This side is only which channel each line goes out on: the
/// package's stdout is what a caller pipes for, so those bytes are relayed
/// as they came, and everything else is a line to read.
pub fn undo(report: &EngineReport) -> CliResult {
    kendex_core::repo_effects::undo(
        &report.plan.scope,
        &report.repo_effects_leaving,
        &report.record,
        &mut |spoken| match spoken {
            Spoken::Stdout(line) => answer(&line),
            Spoken::Note(line) | Spoken::Stderr(line) => ui::report::notice(&line),
        },
    )
    .map_err(|error| error.to_string().into())
}
