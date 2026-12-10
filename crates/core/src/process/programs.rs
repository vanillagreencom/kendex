//! Every program kendex spawns, and what each one is allowed to inherit.
//!
//! Separate from the supervision in `mod.rs` because they are different
//! questions. That file decides how a child is watched — timeout, output
//! cap, killing the tree. This one decides what gets run and under which
//! environment, which is where the security-relevant choices live: which
//! children keep git's redirect variables and which have them scrubbed,
//! whose stdin is the caller's, and how a shell script is spawned on a
//! platform whose kernel does not read `#!`.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;

use super::{Hardened, owned};
use crate::error::{CoreError, Result};

/// Installed scripts keep their caller's settings; trusted verification reads
/// project content without letting that project select the tools it executes.
pub enum ScriptEnvironment {
    Installed,
    Trusted,
}

impl Hardened {
    /// The host executable resolved from a skill's PATH declaration. The
    /// catalog supplies no arguments or working directory; stdin stays closed.
    pub(crate) fn command_version(program: &Path) -> Hardened {
        let mut hardened = Hardened::spawning(program.as_os_str(), owned(&["--version"]));
        hardened.scrub_git_redirects();
        // Version output is metadata, bounded like the frontmatter that
        // requested it so an uncooperative command cannot fill memory.
        hardened.max_output(64 * 1024)
    }

    /// Documented stdio app-server RPC, with the target account's inherited auth.
    /// Model discovery starts no thread, turn, login or account probe.
    pub fn codex_app_server(cwd: &Path) -> Hardened {
        let mut hardened = Hardened::new("codex", owned(&["app-server"]));
        hardened.command.current_dir(cwd);
        hardened.scrub_git_redirects();
        hardened
    }

    pub fn git(args: &[&str], cwd: Option<&Path>) -> Hardened {
        let mut hardened = Hardened::git_command(owned(args), cwd);
        hardened.label = format!("git {}", args.join(" "));
        hardened
    }

    /// git against a downloaded repository. The working tree is pinned on
    /// the command line, where it outranks a `core.worktree` the repository
    /// ships, so the call cannot reach outside `repo`.
    pub fn git_in(repo: &Path, args: &[&str]) -> Hardened {
        let mut pinned = vec![
            OsString::from("--git-dir"),
            repo.join(".git").into_os_string(),
            OsString::from("--work-tree"),
            repo.as_os_str().to_owned(),
        ];
        pinned.extend(owned(args));
        let mut hardened = Hardened::git_command(pinned, Some(repo));
        hardened.label = format!("git {}", args.join(" "));
        hardened
    }

    /// git against a bare mirror in the cache. No working tree is attached,
    /// so no operation on it can write a file anywhere: a mirror only ever
    /// gains objects and refs.
    pub fn git_bare(git_dir: &Path, args: &[&str]) -> Hardened {
        let mut pinned = vec![OsString::from("--git-dir"), git_dir.as_os_str().to_owned()];
        pinned.extend(owned(args));
        let mut hardened = Hardened::git_command(pinned, Some(git_dir));
        hardened.label = format!("git {}", args.join(" "));
        hardened
    }

    /// git materializing a commit out of a bare mirror into `work_tree`.
    /// Both ends are pinned on the command line, where they outrank any
    /// `core.worktree` in the mirror, so the write lands in the directory
    /// named here and nowhere else.
    ///
    /// The one call that writes a working tree kendex then reads, so the
    /// one that settles line endings — `super::MATERIALISING` says why it
    /// goes here and nowhere else. Every other constructor above is either
    /// an inspection or has no working tree to write: `git_bare` attaches
    /// none, and the only clone kendex makes is `--mirror`, which is bare
    /// for the same reason. Conversion happens where git writes files.
    ///
    /// `attr_source` is the tree git reads `.gitattributes` from, in place
    /// of the commit being written and of the working tree it is written
    /// into. Named here rather than settled in `MATERIALISING` because its
    /// value belongs to the repository — the empty tree of that mirror's
    /// object format — and because a caller that has to name it cannot
    /// forget to; `remote::store::attribute_source` is where the value
    /// comes from, and a git too old for the option is refused there,
    /// before this call is spawned, so the reader gets a sentence naming
    /// the version they have rather than git's usage wall. It goes on the
    /// command line as the global option and not as `attr.tree` or
    /// `GIT_ATTR_SOURCE`, which do the same thing on a git that knows
    /// them: an option a git is too old to know is refused by name, where
    /// an unknown config key or environment variable is ignored without a
    /// word and the checkout converts in silence.
    pub fn git_into(
        git_dir: &Path,
        work_tree: &Path,
        attr_source: &str,
        args: &[&str],
    ) -> Hardened {
        let mut pinned = vec![
            OsString::from("--git-dir"),
            git_dir.as_os_str().to_owned(),
            OsString::from("--work-tree"),
            work_tree.as_os_str().to_owned(),
            OsString::from(format!("--attr-source={attr_source}")),
        ];
        pinned.extend(owned(args));
        let mut hardened = Hardened::git_materialising_command(pinned, Some(work_tree));
        hardened.label = format!("git {}", args.join(" "));
        hardened
    }

    pub fn npm(args: &[&str], cwd: Option<&Path>) -> Hardened {
        let mut hardened = Hardened::new("npm", owned(args));
        if let Some(cwd) = cwd {
            hardened.command.current_dir(cwd);
        }
        hardened
    }

    pub fn gh(args: &[&str]) -> Hardened {
        Hardened::new("gh", owned(args))
    }

    /// Run curl without converting native download paths to UTF-8.
    pub fn curl(args: &[impl AsRef<OsStr>]) -> Hardened {
        Hardened::new(
            "curl",
            args.iter().map(|arg| arg.as_ref().to_owned()).collect(),
        )
    }

    /// Build and install a pinned source revision without inheriting a Git
    /// redirect or waiting for credentials on an unattended host.
    pub fn cargo(args: Vec<OsString>) -> Hardened {
        let mut hardened = Hardened::new("cargo", args);
        hardened.scrub_git_redirects();
        hardened
    }

    /// Run the official home skill's builder outside the invoking project.
    pub(crate) fn runtime_setup(program: &Path, home: &Path) -> Result<Hardened> {
        let mut setup =
            Self::package_script(program, Vec::new(), home, ScriptEnvironment::Installed)?;
        let host_home = dirs::home_dir().and_then(|path| crate::paths::canonical(&path).ok());
        if host_home.as_deref() != Some(home) {
            // A debug sandbox or portable home must not prepare the live
            // installation's cache or read its registered projects.
            setup.command.env("KENDEX_REAL_HOME", home);
            for key in [
                "AGENT_RUNTIME_CACHE",
                "XDG_CACHE_HOME",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
                "CARGO_HOME",
                "RUSTUP_HOME",
            ] {
                setup.command.env_remove(key);
            }
        }
        setup.command.env("HOME", home);
        Ok(setup)
    }

    /// The freedesktop tools that make a `.desktop` file the handler for a
    /// URL scheme: `update-desktop-database` over the directory the file
    /// was written to, then `xdg-mime default` naming it. Linux only; the
    /// desktop app registers its `kendex://` scheme through them.
    pub fn update_desktop_database(applications: &Path) -> Hardened {
        Hardened::new(
            "update-desktop-database",
            vec![applications.as_os_str().to_owned()],
        )
    }

    pub fn xdg_mime(args: &[&str]) -> Hardened {
        Hardened::new("xdg-mime", owned(args))
    }

    /// `pacman -Qoq`: the name of the installed package that owns a file,
    /// and nothing else. The update paths ask a distro's own manager who
    /// owns the running bytes rather than reading a layout — four Arch
    /// packages install the same `kendex` command, and two of them track
    /// main where the other two track a release, so the layout cannot tell
    /// them apart; dpkg and rpm below answer for the release's own packages.
    pub fn pacman_owner(path: &Path) -> Hardened {
        Hardened::new(
            "pacman",
            vec![OsString::from("-Qoq"), path.as_os_str().to_owned()],
        )
    }

    /// `dpkg-query -S`: the installed package that owns a file on a dpkg
    /// machine, printed as `<package>: <path>`. Asked for the same reason
    /// as pacman: the `.deb` puts the command where a hand install never
    /// does, and only dpkg can say the file is the package's.
    pub fn dpkg_owner(path: &Path) -> Hardened {
        Hardened::new(
            "dpkg-query",
            vec![OsString::from("-S"), path.as_os_str().to_owned()],
        )
    }

    /// `rpm -qf`: the installed package that owns a file on an rpm machine,
    /// its name alone through the query format.
    pub fn rpm_owner(path: &Path) -> Hardened {
        Hardened::new(
            "rpm",
            vec![
                OsString::from("-qf"),
                OsString::from("--queryformat"),
                OsString::from("%{NAME}\n"),
                path.as_os_str().to_owned(),
            ],
        )
    }

    /// `osascript` running `script`, with `args` as the script's `argv`.
    /// The macOS administrator prompt is reached this way, from a
    /// `do shell script ... with administrator privileges` inside the
    /// script; nothing a caller passes is spliced into the script's text.
    pub fn osascript(script: &str, args: Vec<OsString>) -> Hardened {
        let mut argv = vec![OsString::from("-e"), OsString::from(script)];
        argv.extend(args);
        Hardened::spawning(OsStr::new("/usr/bin/osascript"), argv)
    }

    /// The person's login shell, asked what `PATH` is and nothing else.
    ///
    /// The one child kendex starts before it knows what `PATH` is, which is
    /// the whole point of asking: it is spawned by the path `SHELL` names
    /// rather than resolved on a `PATH` that is wrong by assumption. `-l -c`
    /// is what a terminal window runs, the startup files and then the
    /// command, and `printenv` is the spelling every login shell answers the
    /// same way — in fish `$PATH` is a list, so `echo` would hand back a
    /// space-separated line rather than a `PATH`.
    ///
    /// Startup files are other people's code running before the window
    /// opens, so the supervision matters more than usual: the caller sets a
    /// short timeout, `stdin` is already closed so nothing can wait on a
    /// prompt, and on Unix the shell joins its guard's group so its subprocesses
    /// end at the deadline or when kendex exits during the call.
    pub fn login_shell_path(shell: &Path) -> Hardened {
        Hardened::spawning(shell.as_os_str(), owned(&["-l", "-c", "printenv PATH"]))
    }

    /// One of the package's shell scripts, spawned the way the platform can
    /// actually run it.
    ///
    /// Every script this crate spawns from the package is bash with a `#!`
    /// line. On Unix the kernel reads that line, so the path is the
    /// program. Windows has no such rule — `CreateProcess` would try to
    /// execute the text — so there the interpreter is the program and the
    /// script is its first argument, which is what git itself does when it
    /// runs a hook on Windows, through the `sh` that ships with Git for
    /// Windows — which IS bash, which is why naming it is correct rather
    /// than a hope about POSIX compatibility. A `sh` that is not on PATH
    /// fails as a spawn error naming it, which is a legible answer;
    /// guessing at a shell would not be.
    ///
    /// The scripts ask for bash, and Git for Windows' `sh` IS bash — that
    /// is why naming `sh` there is correct rather than a hope about POSIX
    /// compatibility. The package's own bash-3.2 suite keeps them inside
    /// what that build accepts.
    fn shell_script(program: &Path, args: Vec<OsString>, interpreter: Option<&Path>) -> Hardened {
        #[cfg(unix)]
        {
            let _ = interpreter;
            Hardened::spawning(program.as_os_str(), args)
        }
        #[cfg(not(unix))]
        {
            let mut argv = vec![program.as_os_str().to_owned()];
            argv.extend(args);
            Hardened::spawning(interpreter.unwrap_or(Path::new("sh")).as_os_str(), argv)
        }
    }

    /// A hook body the commit-guards package ships, run from the repository
    /// root as the commit gate.
    ///
    /// The one child here that deliberately keeps git's redirect variables.
    /// Everything else scrubs them, because an inherited `GIT_DIR` would
    /// send a command at the wrong repository; but this child *is* a git
    /// hook body. Git exported those variables for it — `GIT_INDEX_FILE`
    /// naming the temporary index of the commit being made — and a chain
    /// that could not see them would judge the wrong snapshot, passing a
    /// commit nobody checked. Its stdin stays the caller's for the same
    /// reason: the commit-msg lane reads a message from a pipe when git
    /// hands it no file, and `/dev/null` there is an empty message. The
    /// program is never a name a committed file chose: it is the installed
    /// package's own script, at a path this crate derived.
    pub fn guard_hook(program: &Path, args: Vec<OsString>, cwd: &Path) -> Hardened {
        let mut hardened = Hardened::shell_script(program, args, None);
        hardened.command.stdin(Stdio::inherit());
        hardened.command.current_dir(cwd);
        hardened
    }

    /// A management script an installed package ships.
    ///
    /// Not a hook body, so it gets the ordinary scrub. These run git
    /// themselves against the repository they were pointed at, and an
    /// inherited `GIT_DIR` or `GIT_INDEX_FILE` would outrank that and send
    /// them at a different repository — writing hooks into one repo while
    /// reporting about another.
    /// Trusted checkers receive the project through absolute arguments and
    /// run beside their own program, so Windows descendant lookup cannot
    /// search the checked project's current directory.
    pub fn package_script(
        program: &Path,
        args: Vec<OsString>,
        cwd: &Path,
        environment: ScriptEnvironment,
    ) -> Result<Hardened> {
        let (program, launch_cwd, tool_path) = match environment {
            ScriptEnvironment::Installed => (program.to_owned(), cwd.to_owned(), None),
            ScriptEnvironment::Trusted => {
                let boundary = crate::guard::Repo::execution_boundary(cwd)?;
                let trusted = std::fs::canonicalize(program)
                    .map_err(|error| CoreError::io(program, error))?;
                let parent = trusted
                    .parent()
                    .filter(|parent| !parent.starts_with(&boundary))
                    .ok_or_else(|| CoreError::CommandNotStarted {
                        label: program.display().to_string(),
                        why: "trusted checker directory is inside the checked branch".to_owned(),
                    })?;
                let path = trusted_tool_path(program, &boundary)?;
                let parent = crate::paths::reduced(parent);
                (crate::paths::reduced(&trusted), parent, Some(path))
            }
        };
        // Windows executable lookup can search cwd before PATH. Pin the
        // interpreter using the same directories its descendants will see.
        #[cfg(not(unix))]
        let interpreter = tool_path
            .as_ref()
            .map(|path| {
                std::env::split_paths(path)
                    .map(|directory| directory.join("sh.exe"))
                    .find(|candidate| crate::fs::is_executable(candidate))
                    .ok_or_else(|| CoreError::CommandNotStarted {
                        label: program.display().to_string(),
                        why: "trusted PATH contains no sh.exe interpreter".to_owned(),
                    })
            })
            .transpose()?;
        #[cfg(unix)]
        let interpreter: Option<std::path::PathBuf> = None;
        let mut hardened = Hardened::shell_script(&program, args, interpreter.as_deref());
        match tool_path {
            None => hardened.scrub_git_redirects(),
            Some(path) => {
                hardened.command.env_clear();
                hardened.command.env("PATH", path);
                // Windows needs SystemRoot to load system libraries.
                #[cfg(windows)]
                if let Some(value) = std::env::var_os("SystemRoot") {
                    hardened.command.env("SystemRoot", value);
                }
                hardened.command.env("PYTHONNOUSERSITE", "1");
            }
        }
        hardened.command.current_dir(launch_cwd);
        Ok(hardened)
    }
}

fn trusted_tool_path(program: &Path, boundary: &Path) -> Result<OsString> {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let directories: Vec<_> = std::env::split_paths(&inherited)
        .filter(|directory| directory.is_absolute())
        .filter_map(|directory| std::fs::canonicalize(&directory).ok())
        .filter(|directory| directory.is_dir() && !directory.starts_with(boundary))
        .map(|directory| crate::paths::reduced(&directory))
        .collect();
    // env/bash treat an empty PATH entry as cwd. Refuse before spawning when
    // filtering leaves no directories, rather than reintroduce project code.
    if directories.is_empty() {
        return Err(CoreError::CommandNotStarted {
            label: program.display().to_string(),
            why: "trusted PATH contains no tool directories outside the checked branch".to_owned(),
        });
    }
    std::env::join_paths(directories).map_err(|error| CoreError::CommandNotStarted {
        label: program.display().to_string(),
        why: format!("cannot construct trusted PATH: {error}"),
    })
}
