//! A checkout's GitHub repository, as the github package's resolver
//! (`scripts/lib/gh-repo.sh`) names it. That library owns the rule: `gh repo
//! view` in the directory, else the `owner/name` its origin remote names on
//! github.com, judged by the classes GitHub issues. This module runs it
//! through the one runner and never spells the rule again.
//!
//! The read answers the directory's own repository: `GH_REPO` and
//! `GITHUB_REPOSITORY` are set empty for it, since the resolver lets
//! `GH_REPO` win and a value the caller's environment carries for another
//! command must not stand in for the checkout's.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_runtime::host;

/// How long one resolution may take: one `gh repo view` and one git read.
const BOUND: Duration = Duration::from_secs(60);
/// The runner tag a resolution is counted under, whichever duty asked.
const TAG: &str = "repo";

/// Why a directory names no repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// Neither gh nor the origin remote names one: the resolver's exit 1.
    Unresolved,
    /// What was named is not an `owner/name` GitHub issues, the candidate
    /// beside it: the resolver's exit 2.
    SlugForm(String),
    /// The resolver could not be run, or answered outside its contract.
    Failed(String),
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unread::Unresolved => f.write_str("unresolved"),
            Unread::SlugForm(candidate) => write!(f, "slug-form: {candidate}"),
            Unread::Failed(cause) => write!(f, "failed: {cause}"),
        }
    }
}

/// The resolver library as the project at `project` installs the github
/// package.
pub fn resolver(project: &Path) -> PathBuf {
    project.join(".agents/skills/github/scripts/lib/gh-repo.sh")
}

/// The repository of the checkout at `dir`, read by the resolver at
/// `resolver` (`kendex_github_resolve_gh_repo`).
pub fn of(resolver: &Path, dir: &Path) -> Result<String, Unread> {
    resolve(
        resolver,
        Some(dir),
        "kendex_github_resolve_gh_repo",
        None,
        None,
    )
}

/// The remote-tracking ref of the branch a publication from the checkout
/// at `dir` lands on: `WORKTREE_DEFAULT_BRANCH`, else GitHub's default read
/// under the credential `worktree push` selects. A checkout outside GitHub
/// uses `origin/HEAD`.
pub(crate) fn publication_base(project: &Path, dir: &Path) -> Result<String, Unread> {
    resolve(
        &resolver(project),
        Some(dir),
        "kendex_github_default_branch",
        None,
        Some(project),
    )
}

/// Bound CI uses the public GitHub identity of the target checkout's
/// effective origin. Other forges and local origins cannot confirm it.
pub(crate) fn publication_ci_repository(project: &Path, target_common: &Path) -> Option<String> {
    origin(&resolver(project), target_common)
        .ok()
        .map(|repository| repository.to_ascii_lowercase())
}

/// The repository a lane works in: the one its record names, else the
/// fleet's own, the checkout at `project`. A hosted lane's worktree is on
/// the provider's disk, so a lane's repository is never read from it.
pub fn of_lane(recorded: Option<&str>, project: &Path) -> Result<String, Unread> {
    match recorded.filter(|r| !r.is_empty()) {
        Some(repo) => Ok(repo.to_owned()),
        None => of(&resolver(project), project),
    }
}

/// The `owner/name` the origin remote of the checkout at `dir` names on
/// github.com (`kendex_github_origin_slug`): read offline, and not judged
/// by the classes, as the resolver prints it.
pub fn origin(resolver: &Path, dir: &Path) -> Result<String, Unread> {
    resolve(resolver, Some(dir), "kendex_github_origin_slug", None, None)
}

#[derive(Clone, Copy)]
pub(crate) enum EndpointHost {
    Checkout,
    Remote,
}

/// Classify a credential-free effective endpoint with the same identity
/// rules as the checkout's origin, without applying Git rewrites again.
pub(crate) fn public_endpoint(
    resolver: &Path,
    endpoint: &str,
    host: EndpointHost,
) -> Result<String, Unread> {
    if endpoint.contains(['\n', '\r', '\0']) {
        return Err(Unread::Unresolved);
    }
    resolve(
        resolver,
        None,
        "kendex_github_origin_slug",
        Some((endpoint, host)),
        None,
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "the one reader of a checkout's repository, the github package's resolver run through the one runner in that checkout; it acts on nothing"
)]
fn resolve(
    resolver: &Path,
    dir: Option<&Path>,
    function: &'static str,
    endpoint: Option<(&str, EndpointHost)>,
    policy: Option<&Path>,
) -> Result<String, Unread> {
    let library = resolver.display().to_string();
    let place = dir.map(|dir| dir.display().to_string()).unwrap_or_default();
    let policy = policy.map(|dir| dir.display().to_string());
    // gh reads GitHub under the watch's renewed sign-in where one stands.
    let credential = if endpoint.is_some() {
        Vec::new()
    } else {
        crate::watch::github::renewed_credential()
    };
    let mut env = crate::watch::github::credential_env(&credential);
    env.extend([
        ("GH_REPO", OsStr::new("")),
        ("GITHUB_REPOSITORY", OsStr::new("")),
    ]);
    let bash =
        crate::ready::on_path("bash").ok_or_else(|| Unread::Failed("bash unavailable".into()))?;
    let mut args = vec![
        "-c",
        r#"if ! source "$1"; then
                    printf 'default-branch: resolver-library-unreadable\n' >&2
                    exit 3
                fi
                if [ "$2" != kendex_github_default_branch ] && [ "$#" -ge 4 ]; then
                    endpoint=$4
                    git() { printf '%s\n' "$endpoint"; }
                fi
                if [ "${5-}" = remote ]; then
                    # The resolver can classify a literal host without OpenSSH.
                    # This endpoint was selected using the publishing host's config.
                    command() {
                        if [ "$#" -eq 2 ] && [ "$1" = -v ] && [ "$2" = ssh ]; then
                            return 1
                        fi
                        builtin command "$@"
                    }
                fi
                if [ "$2" = kendex_github_default_branch ]; then
                    lib=${1%/*}
                    if ! { source "$lib/repo-settings.sh" && source "$lib/kendex-env.sh" && source "$lib/gh-auth.sh" && source "$lib/settings-names.sh"; }; then
                        printf 'default-branch: settings-library-unreadable\n' >&2
                        exit 3
                    fi
                    # The credential `worktree push` publishes under: the
                    # github settings, a token the checkout configures among
                    # them, then the user ladder's pick, sanitized.
                    if ! kendex_load_project_env "$4" -- "${github_settings_names[@]}"; then
                        printf 'default-branch: publisher-settings-unreadable\n' >&2
                        exit 3
                    fi
                    if [ -z "${WORKTREE_DEFAULT_BRANCH:-}" ]; then
                        kendex_github_apply_selected_auth_token user >/dev/null 2>&1 || true
                        kendex_github_sanitize_gh_env
                    fi
                    rc=0
                    branch=$("$2" "$3") || rc=$?
                    case "$rc" in
                        0) ;;
                        3)
                            git symbolic-ref refs/remotes/origin/HEAD 2>/dev/null && exit 0
                            printf 'default-branch: origin-head-unreadable ref=refs/remotes/origin/HEAD\n' >&2
                            exit 3 ;;
                        *) exit 3 ;;
                    esac
                    printf 'refs/remotes/origin/%s\n' "$branch"
                else
                    "$2" "$3"
                fi"#,
        "repo",
        &library,
        function,
        &place,
    ];
    if let Some(policy) = &policy {
        args.push(policy);
    }
    if let Some((endpoint, host)) = endpoint {
        args.push(endpoint);
        match host {
            EndpointHost::Checkout => {}
            EndpointHost::Remote => args.push("remote"),
        }
    }
    let out = host::run_tagged_in(
        TAG,
        "bash",
        &bash,
        function,
        &args,
        host::Place {
            cwd: dir,
            env: &env,
        },
        BOUND,
    )
    .map_err(|e| Unread::Failed(e.to_string()))?;
    let printed = host::stdout_text(&out).trim().to_owned();
    match out.status.code() {
        Some(0) if !printed.is_empty() => Ok(printed),
        Some(1) => Err(Unread::Unresolved),
        Some(2) => Err(Unread::SlugForm(printed)),
        _ if function == "kendex_github_default_branch" => {
            let stderr = host::stderr_text(&out);
            let diagnostic = stderr
                .lines()
                .find(|line| line.starts_with("default-branch: "))
                .unwrap_or("default-branch: unreadable");
            const KEYRING: &str = "Warning: GH_TOKEN/GITHUB_TOKEN failed gh auth; unsetting them and using gh keyring auth.";
            // The GitHub helper indents gh's output. Only its own header
            // and the auth helper's fixed warning belong in the refusal.
            let mut cause = format!("{} {diagnostic}", out.status);
            if stderr.lines().any(|line| line == KEYRING) {
                cause.push_str(" | ");
                cause.push_str(KEYRING);
            }
            Err(Unread::Failed(cause))
        }
        _ => Err(Unread::Failed(format!(
            "{} {}",
            out.status,
            host::stderr_text(&out).lines().next().unwrap_or("")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::{EndpointHost, Unread, public_endpoint};
    use std::io::Write;

    #[test]
    fn a_remote_endpoint_uses_only_the_literal_forge_identity() {
        let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let library = checkout.join("github/scripts/lib/gh-repo.sh");
        let mut resolver = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            resolver.as_file_mut(),
            "source {:?}\nssh() {{ printf 'hostname github.com\\n'; }}",
            library.display().to_string()
        )
        .unwrap();

        for (endpoint, expected) in [
            ("https://github.com/o/r.git", Ok("o/r".to_owned())),
            ("git@github.com:o/r.git", Ok("o/r".to_owned())),
            ("ssh://git@SSH.GitHub.com:443/o/r.git", Ok("o/r".to_owned())),
            ("git@publishing-host:o/r.git", Err(Unread::Unresolved)),
            ("ssh://git@publishing-host/o/r.git", Err(Unread::Unresolved)),
        ] {
            assert_eq!(
                public_endpoint(resolver.path(), endpoint, EndpointHost::Remote),
                expected,
                "{endpoint}"
            );
        }
        assert_eq!(
            public_endpoint(
                resolver.path(),
                "git@publishing-host:o/r.git",
                EndpointHost::Checkout
            ),
            Ok("o/r".into())
        );
    }
}
