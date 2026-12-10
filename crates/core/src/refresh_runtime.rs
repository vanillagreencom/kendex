//! Foreground runtime setup for the official skills refreshed in a home.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::apply::{Op, Plan};
use crate::env::Env;
use crate::error::{CoreError, Result};
use crate::lock::Lock;
use crate::manifest::{DEFAULT_SOURCE_REPO, Manifest, ManifestFile};
use crate::model::{ItemKind, Scope};
use crate::process::Hardened;
use crate::source_read::SealedSource;

const AGENT: &str = "agent-runtime";
const ORCH: &str = "orch";
const SETUP: &str = "scripts/setup";
// The same preparation budget as agent-runtime/scripts/setup's detached build.
const SETUP_TIMEOUT: Duration = Duration::from_secs(1200);

#[derive(Default)]
pub struct RefreshBuilds {
    before: BTreeMap<PathBuf, Result<Option<String>>>,
}

pub struct BuildNotice {
    pub package: String,
    pub setup: PathBuf,
    pub reason: String,
}

impl RefreshBuilds {
    pub fn capture(env: &Env, plan: &Plan) -> Self {
        // Project manifests are repository input. Refresh's write consent
        // covers the renders and gives no licence to run the project's code.
        if plan.scope != Scope::Global {
            return Self::default();
        }
        let Ok(home) = crate::paths::canonical(&env.home) else {
            return Self::default();
        };
        let before = plan
            .ops
            .iter()
            .filter_map(|planned| match &planned.op {
                Op::WriteTree { root, files, .. }
                    if root.starts_with(&home)
                        && package_name(root).is_some()
                        && files
                            .iter()
                            .any(|(path, _)| path == Path::new("runtime/Cargo.toml")) =>
                {
                    Some((root.clone(), runtime_inputs(&home, root)))
                }
                _ => None,
            })
            .collect();
        Self { before }
    }

    pub fn prepare(self, env: &Env) -> Vec<BuildNotice> {
        if self.before.is_empty() {
            return Vec::new();
        }
        match self.prepare_home(env) {
            Ok(notices) => notices,
            Err(error) => vec![BuildNotice {
                package: "runtime".to_owned(),
                setup: env.global_skills_dir(),
                reason: error.to_string(),
            }],
        }
    }

    fn prepare_home(self, env: &Env) -> Result<Vec<BuildNotice>> {
        let home =
            crate::paths::canonical(&env.home).map_err(|error| CoreError::io(&env.home, error))?;
        let _guard = crate::apply::lock_scope(env, &Scope::Global)?;
        let lock = crate::lock::load(&env.global_lock_file())?;
        let ManifestFile::Current(manifest) = crate::manifest::load(&env.global_manifest_file())?
        else {
            return Ok(Vec::new());
        };
        let sealed = SealedSource::open(&home)?;
        let mut changed = BTreeSet::new();
        let mut notices = Vec::new();
        for (root, before) in self.before {
            if trusted_hash(&root, &manifest, &lock).is_none() {
                continue;
            }
            match before.and_then(|before| Ok(before != runtime_inputs(&home, &root)?)) {
                Ok(true) => {
                    changed.insert(root);
                }
                Ok(false) => {}
                Err(error) => notices.push(notice(&root, error.to_string())),
            }
        }
        // Orch's own setup builds its sibling agent-runtime first. The
        // sibling's input bytes also change the key orch's wrapper uses.
        for agent in changed.clone() {
            if package_name(&agent) == Some(AGENT) {
                let orch = agent.with_file_name(ORCH);
                if trusted_hash(&orch, &manifest, &lock).is_some() {
                    changed.insert(orch);
                }
            }
        }
        let mut covered = BTreeSet::new();
        for orch in changed
            .iter()
            .filter(|root| package_name(root) == Some(ORCH))
        {
            let agent = orch.with_file_name(AGENT);
            match verified_setup(&sealed, orch, &manifest, &lock)
                .and_then(|()| verified_setup(&sealed, &agent, &manifest, &lock))
            {
                Ok(()) => {
                    covered.insert(agent);
                    notices.extend(run_setup(&home, orch));
                }
                Err(reason) => notices.push(notice(orch, reason)),
            }
        }
        for agent in changed
            .iter()
            .filter(|root| package_name(root) == Some(AGENT) && !covered.contains(*root))
        {
            match verified_setup(&sealed, agent, &manifest, &lock) {
                Ok(()) => notices.extend(run_setup(&home, agent)),
                Err(reason) => notices.push(notice(agent, reason)),
            }
        }
        Ok(notices)
    }
}

fn package_name(root: &Path) -> Option<&str> {
    match root.file_name()?.to_str()? {
        name @ (AGENT | ORCH) => Some(name),
        _ => None,
    }
}

// Compare the files named by agent-runtime/scripts/lib/key.sh. The setup
// remains responsible for the exact cache key and the build that uses it.
fn runtime_inputs(home: &Path, root: &Path) -> Result<Option<String>> {
    let runtime = root.join("runtime");
    if crate::fs::entry(&runtime)?.is_none() {
        return Ok(None);
    }
    let sealed = SealedSource::open(home)?;
    let mut inputs = Vec::new();
    for name in ["Cargo.toml", "Cargo.lock"] {
        let path = runtime.join(name);
        if crate::fs::entry(&path)?.is_some() {
            inputs.push((PathBuf::from(name), sealed.read(&path)?));
        }
    }
    let src = runtime.join("src");
    if crate::fs::entry(&src)?.is_some() {
        inputs.extend(
            sealed
                .collect_tree(&src, &[])?
                .into_iter()
                .map(|(path, bytes)| (Path::new("src").join(path), bytes)),
        );
    }
    Ok(Some(crate::hash::hash_files(&inputs)))
}

fn trusted_hash<'a>(root: &Path, manifest: &Manifest, lock: &'a Lock) -> Option<&'a str> {
    lock.entries.values().find_map(|entry| {
        let source = manifest.sources.get(&entry.source)?;
        let repo = source.repo.as_deref()?;
        // These are the catalog hosted by kendex and its standard GitHub
        // transports. A repository with the package name alone grants no
        // licence to run its setup.
        let official = repo.eq_ignore_ascii_case(DEFAULT_SOURCE_REPO)
            || ((repo.starts_with("https://")
                || repo.starts_with("git@github.com:")
                || repo.starts_with("ssh://git@github.com/"))
                && crate::source_ref::owner_repo(repo).as_deref() == Some(DEFAULT_SOURCE_REPO));
        (official
            && source.enabled
            && source.path.is_none()
            && entry.enabled
            && entry.kind == ItemKind::Skill
            && Some(entry.name.as_str()) == package_name(root)
            && entry.source_repo == DEFAULT_SOURCE_REPO
            && entry.source_commit.is_some()
            && entry
                .emitted
                .as_ref()?
                .paths
                .iter()
                .any(|path| path == root))
        .then_some(entry.rendered_hash.as_deref())
        .flatten()
    })
}

fn trusted_render(
    sealed: &SealedSource,
    root: &Path,
    manifest: &Manifest,
    lock: &Lock,
) -> Result<bool> {
    let Some(expected) = trusted_hash(root, manifest, lock) else {
        return Ok(false);
    };
    let files = sealed.collect_tree(root, &crate::source_read::TOOL_CACHES)?;
    Ok(crate::hash::hash_files(&files) == expected)
}

fn verified_setup(
    sealed: &SealedSource,
    root: &Path,
    manifest: &Manifest,
    lock: &Lock,
) -> std::result::Result<(), String> {
    if !trusted_render(sealed, root, manifest, lock).map_err(|error| error.to_string())? {
        return Err(format!(
            "{} does not match the recorded catalog skill",
            root.display()
        ));
    }
    let setup = root.join(SETUP);
    if !crate::fs::is_executable(&setup) {
        return Err(format!("{} is missing or not executable", setup.display()));
    }
    Ok(())
}

fn notice(root: &Path, reason: String) -> BuildNotice {
    BuildNotice {
        package: package_name(root).unwrap_or("runtime").to_owned(),
        setup: root.join(SETUP),
        reason,
    }
}

fn run_setup(home: &Path, root: &Path) -> Option<BuildNotice> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cargo = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    if !std::env::split_paths(&path)
        .any(|dir| crate::fs::is_executable(&home.join(dir).join(cargo)))
    {
        return Some(notice(root, "Cargo is not on PATH".to_owned()));
    }

    let script = Hardened::runtime_setup(&root.join(SETUP), home);
    let output = script.and_then(|script| script.timeout(SETUP_TIMEOUT).run());
    match output {
        Ok(output) if output.status.success() => None,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = stderr
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .map_or_else(|| output.status.to_string(), str::to_owned);
            Some(notice(root, reason))
        }
        Err(error) => Some(notice(root, error.to_string())),
    }
}
