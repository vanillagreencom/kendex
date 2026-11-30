use std::path::PathBuf;

use clap::{Args, Subcommand};
use kendex_core::env::Env;
use kendex_core::error::CoreError;
use kendex_core::model::Scope;
use kendex_core::{discover, settings};

use kendex_core::settings_compare::Answer;

use super::CliResult;
use crate::ui::{self, Cell, Lines, Span, Status, Style, escaped};

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Add a project folder to Projects
    Add {
        path: PathBuf,
        /// Also install package checks there, which run when a session starts
        #[arg(long)]
        drift_hook: bool,
        /// Install this saved template into the project once it is
        /// registered
        #[arg(long)]
        template: Option<String>,
        /// Skip confirmation prompts (with --drift-hook or --template)
        #[arg(short = 'y', long)]
        yes: bool,
        #[command(flatten)]
        throwaway: ThrowawayFlag,
    },
    /// Remove a project from Projects (nothing in its folder is deleted)
    Remove { path: PathBuf },
    /// Point a project on Projects at the folder it was moved to
    Reconnect {
        /// The folder Projects lists now
        #[arg(long)]
        from: PathBuf,
        /// The folder the project is in
        #[arg(long)]
        to: PathBuf,
        /// Join this project with the one Projects already lists at the destination
        #[arg(long)]
        consolidate: bool,
    },
    /// List the projects on Projects
    List {
        /// Print one JSON array on stdout instead of the rows: per project,
        /// `folder` (the registered path), `state` (`ok`, `folder-not-found`,
        /// `not-a-folder` or `unreadable`) and `worktree`, which is null
        /// unless the git repository holding the folder is checked out there
        /// as a linked worktree, and then holds `main`, the main checkout's
        /// path, or null where git could not name it. Only the folder's own
        /// repository counts, including when it is a submodule. Where git
        /// cannot classify the folder, `state` is `git-unclassified`,
        /// `cause` holds the Git error, and `worktree` is null
        #[arg(long)]
        json: bool,
    },
    /// Show the saved settings that differ between the projects on Projects
    Settings {
        #[command(subcommand)]
        action: Option<SettingsCommand>,
    },
    /// Find projects in a folder
    Discover {
        root: PathBuf,
        /// Add every project found to Projects
        #[arg(long)]
        register: bool,
        #[command(flatten)]
        throwaway: ThrowawayFlag,
    },
}

#[derive(Subcommand)]
pub enum SettingsCommand {
    /// Write one setting a package installed in the project declares, then read it back
    ///
    /// The key goes under [env] in the project's kendex.settings.toml, and
    /// nothing else in the project changes. Where a package declaring the
    /// key has a `# values:` line, the value has to be one it lists, and a
    /// value the loaders would refuse stops the set before it writes.
    /// Prints one JSON object on stdout: `key`, `written` (the value
    /// written), `file` (the settings file) and `read`, what the project's
    /// files now hand the package scripts. `read` holds `value`, null where
    /// it cannot be decided, with `problem` and `lines` then, and `layer`:
    /// `private-file`, `nested-settings` or `root-settings` with the `file`
    /// that holds the value, or `template-default` with the `skills`
    /// shipping it. A file above kendex.settings.toml that assigns the key
    /// keeps answering for it, so `read` can differ from `written`. The
    /// environment of this command is left out. A refusal writes nothing,
    /// and its plain stderr line starts `Error: settings-set: refused=REASON
    /// key=KEY`, REASON one of not-declared, not-allowed, credential,
    /// contested, unread or write. A value written but not read back exits
    /// with `Error: settings-set: unread-after-write key=KEY`, and the file
    /// holds the value
    Set {
        key: String,
        value: String,
        /// The project to write, by path, instead of the one the command was typed in
        #[arg(long, value_name = "PATH")]
        project_path: Option<PathBuf>,
    },
}

/// The one answer to the temporary-path refusal, flattened into every
/// verb that can put a folder on the projects list. Most of them register
/// the destination they settle on, and the flag answers for that. On
/// `refresh`, `apply`, `updates` and `update-pi` it answers only for the
/// project a `--project-path` names: those register nothing otherwise, so
/// without that flag beside it the flag decides nothing.
#[derive(Args, Clone, Copy, Default)]
pub struct ThrowawayFlag {
    /// Add a throwaway project to Projects: a folder under a temporary
    /// path, which is otherwise refused
    #[arg(long)]
    pub throwaway: bool,
}

pub fn run(env: &Env, cmd: ProjectCommand) -> CliResult {
    match cmd {
        ProjectCommand::Add {
            path,
            drift_hook,
            template,
            yes,
            throwaway,
        } => {
            let style = ui::style();
            ui::stderr(&style.header("project add", &[Span::Command(&path.display().to_string())]));
            // With a template, registering and filling the project is
            // one path — the template lands before the hook offer rather
            // than as a second command somebody has to know about — and
            // the registration is the install's own, made on the strength
            // of what landed: a template nobody saved, one with an
            // unreachable member, a missing answer in a run with nobody to
            // ask, or a package no tool on this machine can take refuses
            // with the registry untouched. This crate's rule is that a
            // verb needing input fails naming the flag before its first
            // write.
            match &template {
                Some(name) => {
                    let planned =
                        super::template_cmd::plan_install(env, name, Some(&path), throwaway)?;
                    super::template_cmd::confirm_install(&planned, yes)?;
                    super::template_cmd::run_install(env, &planned)?;
                }
                None => {
                    registrable(env, &path, throwaway)?;
                    settings::register_project(env, &path)?;
                    ui::stdout(&folder_line(&style, Status::Done, "registered ", &path, ""));
                }
            }
            offer_to_manage(env, &path);
            match drift_hook {
                true => {
                    let scope = kendex_core::model::Scope::Project { root: path.clone() };
                    super::drift_hook::install(env, &scope, yes)?;
                }
                // Registration is where the drift hook is offered: agents in
                // this project start blind until it is installed.
                false => ui::stdout(&style.report_row(
                    Status::Notice,
                    &[Span::Prose(
                        "the drift-hook verb installs package checks, which run when a session starts",
                    )],
                    "tip: ",
                )),
            }
        }
        ProjectCommand::Remove { path } => {
            let style = ui::style();
            ui::stderr(&style.header(
                "project remove",
                &[Span::Command(&path.display().to_string())],
            ));
            settings::unregister_project(env, &path)?;
            ui::stdout(&folder_line(&style, Status::Done, "removed ", &path, ""));
        }
        ProjectCommand::Reconnect {
            from,
            to,
            consolidate,
        } => {
            let style = ui::style();
            ui::stderr(&style.header(
                "project reconnect",
                &[Span::Command(&from.display().to_string())],
            ));
            let (plan, _, _) = settings::relocate_project(env, &from, &to, consolidate)?;
            ui::stdout(&reconnected(&style, &plan));
        }
        ProjectCommand::List { json } => list(env, json)?,
        ProjectCommand::Settings { action } => settings(env, action)?,
        ProjectCommand::Discover {
            root,
            register,
            throwaway,
        } => {
            let style = ui::style();
            ui::stderr(&style.header(
                "project discover",
                &[Span::Command(&root.display().to_string())],
            ));
            let found_projects = discover::discover_projects(&root)?;
            // Every folder is judged before the first is registered, so a
            // refusal registers nothing rather than the ones sorted ahead
            // of it.
            if !register {
                ui::stdout(&found(&style, &found_projects));
                return Ok(());
            }
            for found in &found_projects {
                registrable(env, found, throwaway)?;
            }
            for found in &found_projects {
                // Each line is said as its registration lands, so a later
                // failure does not hide the folders already added.
                match settings::register_project(env, found) {
                    Ok(_) => {
                        ui::stdout(&folder_line(&style, Status::Done, "registered ", found, ""))
                    }
                    Err(CoreError::ProjectAlreadyRegistered { .. }) => ui::stdout(&folder_line(
                        &style,
                        Status::Notice,
                        "already registered ",
                        found,
                        "",
                    )),
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    Ok(())
}

/// One folder and what was done to it. The folder is drawn whole, never
/// broken; plain is the sentence scripts read.
fn folder_line(
    style: &Style,
    status: Status,
    lead: &str,
    folder: &std::path::Path,
    tail: &str,
) -> Vec<String> {
    let folder = folder.display().to_string();
    style.report_row(
        status,
        &[Span::Prose(lead), Span::Command(&folder), Span::Prose(tail)],
        "",
    )
}

/// A project moved: where Projects listed it, where it is now, and what
/// was already recorded at the destination.
fn reconnected(style: &Style, plan: &settings::Relocation) -> Vec<String> {
    use settings::Standing;
    let (from, to) = (
        plan.from.display().to_string(),
        plan.to.display().to_string(),
    );
    // The standings that refuse a move never reach here: the relocation
    // returned their refusal instead of a plan.
    let standing = match plan.standing {
        Standing::Registered => "  (joined with the project already listed there)",
        Standing::NoRecord => "  (no packages recorded there)",
        Standing::Moved
        | Standing::Settled
        | Standing::Unchanged
        | Standing::FolderMissing { .. }
        | Standing::RecordUnreadable { .. }
        | Standing::RecordElsewhere { .. } => "",
    };
    style.report_row(
        Status::Done,
        &[
            Span::Command(&from),
            Span::Prose(" is now at "),
            Span::Command(&to),
            Span::Prose(standing),
        ],
        "",
    )
}

/// The project folders discovery found, one per line plain.
fn found(style: &Style, folders: &[PathBuf]) -> Vec<String> {
    let rows: Vec<Vec<Cell>> = folders
        .iter()
        .map(|folder| vec![Cell::default().copy(folder.display().to_string())])
        .collect();
    style.report_table(
        "projects found",
        &["folder"],
        &rows,
        ui::report::PlainColumns::Joined,
    )
}

/// The projects this machine tracks, one per line, each with what is
/// wrong with it or what it is; with `json`, the same answers as one
/// document whose fields a program reads apart.
///
/// The rows cannot carry a folder exactly: the escaping that keeps a line
/// safe to print spells a newline the way a folder named with a backslash
/// and an `n` is spelled, and a folder may end in the text of a note. The
/// document is the form a consumer such as Jarvis routes a write by.
fn list(env: &Env, json: bool) -> CliResult {
    let projects = settings::load(env)?.projects;
    if json {
        let mut listed = Vec::with_capacity(projects.len());
        for project in &projects {
            listed.push(listed_entry(project)?);
        }
        super::answer(&serde_json::to_string_pretty(&listed)?);
        return Ok(());
    }
    let style = ui::style();
    let count = projects.len();
    ui::stderr(&style.header(
        "project list",
        &[Span::Prose(&format!(
            "{count} project{}",
            if count == 1 { "" } else { "s" }
        ))],
    ));
    for project in projects {
        let state = match kendex_core::scan::missing_why(&project) {
            Some(missing) => Listed::Missing(missing),
            // A git that cannot answer says nothing rather than guessing:
            // an entry annotated from a failed read would claim a
            // repository relationship nobody established.
            None => match linked_worktree(&project) {
                Ok(Some(linked)) => Listed::Worktree(linked),
                Ok(None) | Err(_) => Listed::Folder,
            },
        };
        ui::stdout(&listed_row(&style, &project, &state));
    }
    Ok(())
}

/// What `project list` says about one registered folder.
enum Listed {
    Folder,
    Worktree(Linked),
    /// A folder nobody could read answers no question about the
    /// repository it might be in.
    Missing(kendex_core::scan::MissingWhy),
}

/// One project row: the folder drawn whole, and what is wrong with it or
/// what it is. A folder that is not there blocks every write into it, so
/// it is drawn as a failure.
fn listed_row(style: &Style, project: &std::path::Path, state: &Listed) -> Vec<String> {
    use kendex_core::decision::Need;
    use kendex_core::scan::MissingWhy;
    let (need, said) = match state {
        Listed::Folder => (Need::Notice, String::new()),
        Listed::Worktree(Linked { main: Some(main) }) => {
            (Need::Notice, format!("  (worktree of {})", main.display()))
        }
        Listed::Worktree(Linked { main: None }) => (Need::Notice, "  (worktree)".to_owned()),
        Listed::Missing(MissingWhy::Gone) => (Need::Blocked, "  (folder not found)".to_owned()),
        Listed::Missing(MissingWhy::NotAFolder) => (Need::Blocked, "  (not a folder)".to_owned()),
        Listed::Missing(MissingWhy::Unreadable { .. }) => {
            (Need::Blocked, "  (folder could not be read)".to_owned())
        }
    };
    let folder = project.display().to_string();
    style.report_row(
        Status::of(need),
        &[Span::Command(&folder), Span::Prose(&said)],
        "",
    )
}

/// One registered folder as `project list --json` prints it.
///
/// Only `ok` entries provide a Git result a consumer can route by.
fn listed_entry(project: &std::path::Path) -> Result<serde_json::Value, Lines> {
    use kendex_core::scan::MissingWhy;
    let unread = |cause: String| {
        Lines(format!(
            "project-list-unread={}\n{}",
            escaped(&project.display().to_string()),
            escaped(&cause)
        ))
    };
    let exact = |path: &std::path::Path| {
        path.to_str().map(str::to_owned).ok_or_else(|| {
            unread(format!(
                "{} is not UTF-8 and has no exact JSON form",
                path.display()
            ))
        })
    };
    let folder = exact(project)?;
    let missing = kendex_core::scan::missing_why(project);
    let state = match &missing {
        None => "ok",
        Some(MissingWhy::Gone) => "folder-not-found",
        Some(MissingWhy::NotAFolder) => "not-a-folder",
        Some(MissingWhy::Unreadable { .. }) => "unreadable",
    };
    let worktree = match missing {
        Some(_) => serde_json::Value::Null,
        None => match linked_worktree(project) {
            Ok(None) => serde_json::Value::Null,
            Ok(Some(Linked { main })) => serde_json::json!({
                "main": main.as_deref().map(exact).transpose()?,
            }),
            Err(error) => {
                return Ok(serde_json::json!({
                    "folder": folder,
                    "state": "git-unclassified",
                    "cause": error.to_string(),
                    "worktree": null,
                }));
            }
        },
    };
    Ok(serde_json::json!({
        "folder": folder,
        "state": state,
        "worktree": worktree,
    }))
}

/// Where the saved settings of the listed projects differ: each value,
/// the projects holding it and the file it comes from, then the projects
/// that could not be read. Agreement is silent, and a difference is a
/// report, never a failure.
fn compare_settings(env: &Env) -> CliResult {
    let projects = settings::load(env)?.projects;
    let compared = kendex_core::settings_compare::compare_settings(env, &projects);
    let style = ui::style();
    let count = compared.projects.len();
    ui::stderr(&style.header(
        "project settings",
        &[Span::Prose(&format!(
            "{count} project{}",
            if count == 1 { "" } else { "s" }
        ))],
    ));
    ui::stderr(&style.note(&[Span::Prose(
        "This report does not include values from the environment of this command.",
    )]));
    for differing in &compared.differing {
        ui::stderr(&style.section(&differing.key, differing.answers.len(), Status::Decision));
        for one in &differing.answers {
            // A value and a file name are drawn verbatim: prose is
            // re-spaced, and two values differing only in their spaces
            // would show as one.
            let (text, verbatim) = match &one.answer {
                Answer::Value(value) => (format!("\"{value}\""), true),
                Answer::Undecided { problem, lines } if lines.is_empty() => {
                    (format!("unknown: {problem}"), false)
                }
                Answer::Undecided { problem, lines } => (
                    format!(
                        "unknown: {problem} ({})",
                        kendex_core::settings_file::lines_phrase(lines)
                    ),
                    false,
                ),
            };
            let label = match verbatim {
                true => Span::Verbatim(&text),
                false => Span::Prose(&text),
            };
            ui::stderr(&style.row(Status::Decision, &[label], None));
            for holder in &one.holders {
                let project = holder.project.display().to_string();
                let layer = holder.layer.to_string();
                ui::stderr(&style.detail(
                    None,
                    &[
                        Span::Command(&project),
                        Span::Prose(" from "),
                        Span::Verbatim(&layer),
                    ],
                ));
            }
        }
    }
    if !compared.unread.is_empty() {
        ui::stderr(&style.section("not read", compared.unread.len(), Status::Failed));
        for unread in &compared.unread {
            let project = unread.project.display().to_string();
            let reason = unread.reason.to_string();
            ui::stderr(&style.row(Status::Failed, &[Span::Command(&project)], None));
            ui::stderr(&style.detail(None, &[Span::Prose(&reason)]));
        }
    }
    ui::stderr(
        &match (compared.differing.len(), compared.unread.is_empty()) {
            (0, true) => style.summary(Status::Done, "no saved settings differ"),
            (0, false) => style.summary(
                Status::Notice,
                "no saved settings differ between the projects that were read",
            ),
            (count, _) => style.summary(Status::Notice, &format!("{count} saved settings differ")),
        },
    );
    Ok(())
}

fn settings(env: &Env, action: Option<SettingsCommand>) -> CliResult {
    match action {
        None => compare_settings(env),
        Some(SettingsCommand::Set {
            key,
            value,
            project_path,
        }) => set_setting(env, &key, &value, project_path.as_deref()),
    }
}

/// Write one declared setting and answer, as JSON, what the loaders read
/// for it afterwards. The answer is the verb's whole output: an app reads
/// it, so nothing else is drawn.
fn set_setting(
    env: &Env,
    key: &str,
    value: &str,
    project_path: Option<&std::path::Path>,
) -> CliResult {
    use kendex_core::error::CoreError;
    use kendex_core::settings_compare::Layer;
    use kendex_core::settings_file::SettingsRefusal;
    use kendex_core::settings_secret::SecretRefusal;
    use kendex_core::settings_view::SetRefusal;
    let root = super::resolve_scopes_at(env, crate::scope::ScopeFilter::Project, project_path)?
        .into_iter()
        .find_map(|scope| match scope {
            Scope::Project { root } => Some(root),
            Scope::Global => None,
        })
        .ok_or("no project to write")?;
    let set =
        kendex_core::settings_view::set_setting(env, &root, key, value).map_err(|refusal| {
            let reason = match &refusal {
                SetRefusal::Write(CoreError::SettingsRefused(
                    SettingsRefusal::NotDeclaredHere { .. } | SettingsRefusal::Undeclared { .. },
                )) => "refused=not-declared",
                SetRefusal::NotListed { .. }
                | SetRefusal::Write(CoreError::SettingsRefused(SettingsRefusal::Value {
                    ..
                })) => "refused=not-allowed",
                SetRefusal::Credential { .. } => "refused=credential",
                SetRefusal::Write(CoreError::SecretRefused(SecretRefusal::Sensitivity {
                    ..
                })) => "refused=contested",
                SetRefusal::Unread { .. } => "refused=unread",
                SetRefusal::Write(_) => "refused=write",
                SetRefusal::ReadBack { .. } => "unread-after-write",
            };
            format!("settings-set: {reason} key={key}; {refusal}")
        })?;
    let (answer, layer) = &set.read;
    let mut read = match layer {
        Layer::PrivateFile { file } => serde_json::json!({ "layer": "private-file", "file": file }),
        Layer::NestedSettings => serde_json::json!({
            "layer": "nested-settings",
            "file": kendex_core::settings_secret::NESTED_SETTINGS_FILE,
        }),
        Layer::RootSettings => serde_json::json!({
            "layer": "root-settings",
            "file": kendex_core::settings_seed::SETTINGS_FILE,
        }),
        Layer::TemplateDefault { skills } => {
            serde_json::json!({ "layer": "template-default", "skills": skills })
        }
    };
    match answer {
        Answer::Value(value) => read["value"] = value.as_str().into(),
        Answer::Undecided { problem, lines } => {
            read["value"] = serde_json::Value::Null;
            read["problem"] = problem.as_str().into();
            read["lines"] = lines.as_slice().into();
        }
    }
    super::answer(&serde_json::to_string_pretty(&serde_json::json!({
        "key": key,
        "written": value,
        "file": set.file,
        "read": read,
    }))?);
    Ok(())
}

/// A listed project whose own repository is checked out there as a linked
/// git worktree: `main` is that repository's main checkout, or `None` where
/// git could not name it.
struct Linked {
    main: Option<std::path::PathBuf>,
}

/// Whether the repository holding a listed project is checked out there as
/// a linked git worktree, `None` where it is not; an error where git could
/// not answer. A nested repository, a submodule among them, probes as its
/// own main checkout even inside a linked worktree: this answers for the
/// folder's own repository, not one enclosing it, which
/// `Repo::enclosing_linked` does.
///
/// A linked git worktree carrying declarations of its own is a project in
/// its own right, and it sits on this list beside the checkout it was
/// added from — two entries, two manifests, two installs. Which is which
/// is not readable from the paths, so the list says it.
fn linked_worktree(project: &std::path::Path) -> Result<Option<Linked>, CoreError> {
    let Some(repo) = kendex_core::guard::Repo::probe(project)? else {
        return Ok(None);
    };
    if !repo.is_linked() {
        return Ok(None);
    }
    Ok(Some(Linked {
        main: repo.main_checkout().ok(),
    }))
}

/// Whether a folder may go on the projects list, asked by every
/// registering verb before its first write: a run that refused only once
/// it had installed would leave packages in a folder it then would not
/// register.
///
/// The rule is core's, `settings::refuse_temporary`; what is added here is
/// the flag that answers it and the line that names the flag.
pub fn registrable(env: &Env, root: &std::path::Path, flag: ThrowawayFlag) -> CliResult {
    if flag.throwaway {
        return Ok(());
    }
    match settings::refuse_temporary(env, root) {
        Ok(()) => Ok(()),
        // Core escaped the path where it composed the first line, so the
        // break between the two is the message's own.
        Err(refused @ CoreError::TemporaryProject { .. }) => Err(Lines(format!(
            "{refused}\npass --throwaway to add a throwaway project to Projects anyway"
        ))
        .into()),
        Err(error) => Err(error.into()),
    }
}

/// Whether the project a `--project-path` named may go on the projects
/// list, asked by the whole-scope writing verbs before their first write.
///
/// The registration itself comes after the write, under the rule
/// [`register_target`] owns — but the refusal cannot wait for it: a run
/// that installed and only then declined to register would leave packages
/// in a folder kendex does not track. So the rule every registering verb
/// asks is asked here too, on the root resolution already settled on, and
/// `--throwaway` beside `--project-path` is what answers it.
///
/// Asked on the resolved root alone, before any declaration is read, so a
/// run that would have found nothing to register is refused here too. The
/// alternative is reading a project to decide whether it may be read.
///
/// A run with no named project registers nothing and is asked nothing:
/// writing the project a command was typed in is what every release
/// before `--project-path` did, and it never touched the registry. Nor is
/// a linked git worktree, which [`register_target`] never lists.
///
/// Whether a root lies inside a linked worktree, its own repository's or
/// one enclosing that repository, is settled here, once, and the
/// [`Registering`] returned is what [`register_target`] spends after the
/// write. A git that cannot answer refuses the run here, before anything
/// is written, rather than reading as a main checkout and listing a
/// worktree nobody classified.
pub fn target_registrable(
    env: &Env,
    target: &crate::flags::ProjectTargetFlag,
    scopes: &[Scope],
) -> Result<Registering, Box<dyn std::error::Error>> {
    if target.path().is_none() {
        return Ok(Registering::Nothing);
    }
    let mut worktrees = Vec::new();
    for scope in scopes {
        let Scope::Project { root } = scope else {
            continue;
        };
        match kendex_core::guard::Repo::enclosed_by_linked(root)? {
            true => worktrees.push(root.clone()),
            false => registrable(env, root, target.throwaway)?,
        }
    }
    Ok(Registering::Named { worktrees })
}

/// What a run puts on the projects list after its write, settled before
/// it by [`target_registrable`].
pub enum Registering {
    /// No `--project-path`, or a run that writes nothing: no registration.
    Nothing,
    /// A named project, registered unless its root is one of these linked
    /// git worktrees.
    Named { worktrees: Vec<PathBuf> },
}

/// The project a `--project-path` named, on the projects list now that the
/// run has written it.
///
/// **The rule lives here, and every other surface stating it points at
/// this function.** A named run registers the project it resolved once it
/// has got through that project's write, whether the write had work to do
/// or the place was already up to date. A run that never reaches the
/// write leaves the list as it found it: `apply --plan` and a bare
/// `updates` listing, which write nothing by design; a scope that
/// declares nothing, which neither `apply` nor `refresh` lists even where
/// an old lock still names installs in it; a scope whose plan failed, or
/// came back with a failure to report and nothing to write, which is a
/// run that exits nonzero; and a confirmation the reader declined —
/// except in `refresh`,
/// where a Pi settle before the final confirm has already written what
/// this then registers. A write that landed counts as got through
/// whatever fails after or beside it: an `apply` whose effects step
/// failed, an `update-pi` scope where one package installed and another
/// did not.
///
/// A named root inside a linked git worktree, a repository nested in one
/// included, is never registered, and no flag changes that: a worktree is removed when its lane ends, and an
/// entry for it would outlive it on every projects list. The run says so
/// in one `worktree-not-listed=<root>` line instead. A person who wants
/// one listed names it to `project add`, the explicit door, which lists
/// any folder it is given.
///
/// Called by `refresh`, `apply`, `updates --apply` and `update-pi` after
/// the write, with the [`Registering`] their preflight settled, and
/// registers only where the destination was named: a walked-up project is
/// the one the command was typed in, which those verbs have never
/// registered.
pub fn register_target(env: &Env, registering: &Registering, scope: &Scope) -> CliResult {
    let Registering::Named { worktrees } = registering else {
        return Ok(());
    };
    if let Scope::Project { root } = scope
        && worktrees.contains(root)
    {
        ui::stdout(&folder_line(
            &ui::style(),
            Status::Notice,
            "worktree-not-listed=",
            root,
            ": a linked git worktree is not added to your projects",
        ));
        return Ok(());
    }
    register_destination(env, scope)
}

/// Put the folder an install has just written into on the list of projects
/// the app and `project list` read.
///
/// Called after the write by every verb that installs into a project
/// scope. Without it the CLI wrote packages into a folder the app had
/// never heard of, and the only way to see them was a second command
/// nobody was told about.
///
/// A global install reaches here and registers nothing: the personal scope
/// is not a project, and the folder the command was typed in is not where
/// the packages went.
///
/// A registry that refuses is not a failed install. The packages are on
/// disk, the run has already reported them, and what this returns names
/// the folder they are in — so the retry is the registration on its own.
/// Running the install again to repair the registry would mutate packages
/// a second time for a write that never touches them.
pub fn register_destination(env: &Env, scope: &Scope) -> CliResult {
    let Scope::Project { root } = scope else {
        return Ok(());
    };
    match settings::ensure_project_registered(env, root) {
        // Said only where there was something to say: a project kendex
        // already tracks is the ordinary case, and a line about it under
        // every install is a line nobody reads.
        Ok(registered) if registered.added => {
            ui::stdout(&folder_line(
                &ui::style(),
                Status::Done,
                "added ",
                &registered.root,
                " to your projects",
            ));
            Ok(())
        }
        Ok(_) => Ok(()),
        // Two facts and one next step, and the packages are the fact that
        // has to survive: a reader told only that something failed runs
        // the install again. The breaks are this message's own, so both
        // values are escaped where they are composed.
        Err(error) => Err(Lines(format!(
            "the packages are installed in {}, and the folder could not be put on your projects list: {}\nthe project add verb, given that path, is the retry — the packages are installed already, so do not run the install again",
            escaped(&root.display().to_string()),
            escaped(&error.to_string()),
        ))
        .into()),
    }
}

/// What a freshly registered project already holds that nothing manages.
/// Said at registration rather than left for a later visit: content nobody
/// knows is there is content nobody chooses about, and the offer names the
/// command that takes it.
///
/// One line per item, not per row: several tools reading one shared folder
/// produce a row each, and adoption takes that folder for all of them in a
/// single pass. A command per row would run the same move repeatedly, and
/// each run after the first would find nothing there.
fn offer_to_manage(env: &Env, root: &std::path::Path) {
    let scope = kendex_core::model::Scope::Project {
        root: root.to_path_buf(),
    };
    let rows = kendex_core::engine::unmanaged_here(env, &scope);
    ui::stdout(&offer_lines(&ui::style(), root, &grouped(&rows)));
}

/// The offer: how many items nothing manages, then each with the command
/// that takes it. A choice left to the reader, so drawn as a decision.
fn offer_lines(style: &Style, root: &std::path::Path, items: &[Offer]) -> Vec<String> {
    use kendex_core::decision::Need;
    if items.is_empty() {
        return Vec::new();
    }
    let mut lines = style.report_row(
        Status::of(Need::Decision),
        &[Span::Prose(&format!(
            "{} package{} here {} not managed by kendex yet:",
            items.len(),
            if items.len() == 1 { "" } else { "s" },
            if items.len() == 1 { "is" } else { "are" }
        ))],
        "",
    );
    for item in items {
        // Runnable as printed, from wherever this was typed: `adopt` acts on
        // the current project and defaults to Claude Code, so the line names
        // the project and every tool the item sits at.
        let tools: String = item
            .harnesses
            .iter()
            .map(|harness| format!(" --harness {harness}"))
            .collect();
        let what = format!(
            "{} {} [{}]  (",
            item.kind.name(),
            item.name,
            item.tools.join(", ")
        );
        let command = format!(
            "cd {} && kendex adopt {} {}{tools}",
            kendex_core::names::quoted(&root.display().to_string()),
            item.kind.name(),
            item.name,
        );
        lines.extend(style.report_detail(
            &[
                Span::Prose(&what),
                Span::Command(&command),
                Span::Prose(")"),
            ],
            "  - ",
        ));
    }
    lines
}

/// One offer: an item, and every tool holding it at the same place.
struct Offer {
    kind: kendex_core::model::ItemKind,
    name: String,
    /// Tool ids, for the command; display names, for the line.
    harnesses: Vec<&'static str>,
    tools: Vec<&'static str>,
}

/// The rows folded onto the item each one is about. Rows sharing a kind,
/// a name and a path are one item several tools read, which adoption takes
/// in one pass; anything else is a separate item that happens to share a
/// name.
fn grouped(rows: &[kendex_core::engine::DriftRow]) -> Vec<Offer> {
    let mut items: Vec<(String, Offer)> = Vec::new();
    for row in rows {
        let key = format!("{}\u{1}{}\u{1}{}", row.kind.name(), row.name, row.detail);
        match items.iter_mut().find(|(held, _)| *held == key) {
            Some((_, offer)) => {
                if !offer.harnesses.contains(&row.harness.name()) {
                    offer.harnesses.push(row.harness.name());
                    offer.tools.push(row.harness.display_name());
                }
            }
            None => items.push((
                key,
                Offer {
                    kind: row.kind,
                    name: row.name.clone(),
                    harnesses: vec![row.harness.name()],
                    tools: vec![row.harness.display_name()],
                },
            )),
        }
    }
    items.into_iter().map(|(_, offer)| offer).collect()
}

#[cfg(test)]
mod tests;
