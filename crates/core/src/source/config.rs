//! A catalog's own configuration — `kendex.toml` plus a Claude plugin
//! registry where one exists — and the item lookups that read it.
//!
//! Presence selects the mode and breakage never falls through to a
//! different one: a control file that exists but cannot be read makes the
//! source unusable with a finding, because serving defaults instead would
//! silently offer a different catalog than the author published.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::error::{CoreError, Result};
use crate::model::ItemKind;
use crate::source_read::SealedSource;

use super::bundles::{self, CatalogBundle};
use super::catalog;
use super::discover::{self, CatalogMode, Discovery};
use super::meta::MarketplaceMeta;
use super::plugin_registry::{self, CatalogFinding, Registry};

pub(crate) mod agent_names;

/// Source-side layout + mapping tables, read leniently — source catalogs are
/// v1-format repos (no schema key). An optional engine minimum is strict;
/// absent keys keep the existing reading contract.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceConfig {
    /// Resolved provenance, supplied by `source_config_for` for local lookup.
    pub(crate) provenance: String,
    pub agent_dirs: Vec<String>,
    pub skill_dirs: Vec<String>,
    pub agent_skills: BTreeMap<String, Vec<String>>,
    pub role_skills: BTreeMap<String, Vec<String>>,
    pub frontmatter: BTreeMap<String, BTreeMap<String, crate::manifest::FrontmatterOverrides>>,
    pub role_policy: Option<crate::render::agent::RolePolicy>,
    pub agent_prompt_prefix: Option<String>,
    /// The curated sets this catalog offers by name. Empty for a
    /// plugin-registry-shaped catalog, whose plugins are its sets.
    pub bundles: BTreeMap<String, CatalogBundle>,
    /// The sets this catalog declares in a shape the reader will not read,
    /// by name with the problem. Not offered, and a lookup for one of these
    /// names refuses with the problem rather than answering "no such set".
    pub unreadable_bundles: BTreeMap<String, String>,
    /// The `[bundles]` table written in a shape the reader will not read, so
    /// the catalog offers no set and no name is known to refuse under.
    pub unreadable_bundle_table: Option<String>,
    /// What the catalog says about itself in `[marketplace]`, capped.
    pub marketplace: Option<MarketplaceMeta>,
    /// Set when the source carries a plugin registry: its items live
    /// one plugin deep and are named `<plugin>/<item>`. The kind directories
    /// at the root are not read in that case — the registry says what the
    /// catalog offers, and reading both would offer the same file twice.
    pub plugin_registry: Option<Registry>,
    /// The precedence's verdict for this source.
    pub mode: CatalogMode,
    /// What the search table found, in [`CatalogMode::Discovered`] only.
    pub discovery: Discovery,
    /// What is wrong with the control file itself.
    pub config_findings: Vec<CatalogFinding>,
    /// The items this catalog retired, by kind and name, each with the
    /// one-line migration a consumer still declaring it reads; empty where
    /// the catalog gave none.
    pub retired: BTreeMap<(ItemKind, String), String>,
    /// The sets this catalog retired, by name, each with its migration
    /// line as [`SourceConfig::retired`] carries an item's.
    pub retired_bundles: BTreeMap<String, String>,
}

impl SourceConfig {
    pub(crate) fn agent_overrides(
        &self,
        harness: &str,
        name: &str,
        project: Option<&crate::manifest::FrontmatterOverrides>,
    ) -> crate::manifest::FrontmatterOverrides {
        let catalog = self
            .frontmatter
            .get(harness)
            .and_then(|items| items.get(name));
        let mut overrides = crate::render::agent::merge_overrides(catalog, project);
        if overrides.prompt_prefix.is_none() {
            overrides
                .prompt_prefix
                .clone_from(&self.agent_prompt_prefix);
        }
        overrides
    }

    /// Everything wrong with the catalog, wherever it was read from.
    pub fn findings(&self) -> impl Iterator<Item = &CatalogFinding> {
        self.config_findings
            .iter()
            .chain(
                self.plugin_registry
                    .iter()
                    .flat_map(|registry| registry.findings.iter()),
            )
            .chain(self.discovery.findings.iter())
    }

    /// Whether this reading answers with less than the catalog offers: an
    /// unusable control file, or a set whose body will not read. Nothing
    /// deciding a removal reads such a catalog as the whole truth — a sweep
    /// that deletes files on a catalog-side typo fails in the wrong
    /// direction, and holding an orphan whose sibling set reads fine is the
    /// visible, recoverable cost of that.
    pub fn hides_content(&self) -> bool {
        self.mode == CatalogMode::Unusable
            || !self.unreadable_bundles.is_empty()
            || self.unreadable_bundle_table.is_some()
    }

    /// What [`SourceConfig::hides_content`] turned on, in the catalog's own
    /// words, and `None` on exactly the readings where it answers no.
    ///
    /// A removal that keeps files says why, and it must not name a cause the
    /// verdict did not turn on. [`SourceConfig::findings`] is not that
    /// answer: it carries advisory findings a working catalog also has, in
    /// the order they were read, so its head is `[marketplace]` for a
    /// catalog whose sets are what will not read.
    pub fn hidden_content(&self) -> Option<String> {
        if !self.hides_content() {
            return None;
        }
        // Each problem opens with the `[bundles.<name>]` it belongs to,
        // or with `bundles` when the table itself is what will not read.
        let mut hidden: Vec<String> = self
            .unreadable_bundle_table
            .iter()
            .chain(self.unreadable_bundles.values())
            .cloned()
            .collect();
        if self.mode == CatalogMode::Unusable {
            // `unusable` is the only place this mode is set, and it pushes
            // the finding saying why in the same call and then returns, so
            // nothing advisory has been read into the list yet.
            hidden.extend(self.config_findings.iter().map(CatalogFinding::to_string));
        }
        // A verdict reached on something neither of those reports would
        // leave a kept file with no account of itself.
        if hidden.is_empty() {
            hidden.push("it answered with less than it offers".to_owned());
        }
        Some(hidden.join("; "))
    }

    /// The migration line for an item this catalog retired, `None` for one
    /// it did not.
    pub fn retired(&self, kind: ItemKind, name: &str) -> Option<&str> {
        self.retired
            .get(&(kind, name.to_owned()))
            .map(String::as_str)
    }

    /// The migration line for a set this catalog retired, `None` for one it
    /// did not.
    pub fn retired_bundle(&self, name: &str) -> Option<&str> {
        self.retired_bundles.get(name).map(String::as_str)
    }

    fn unusable(&mut self, file: &'static str, problem: String, fix: &str) {
        self.config_findings
            .push(CatalogFinding::new(file, problem, fix));
        self.mode = CatalogMode::Unusable;
        self.agent_dirs.clear();
        self.skill_dirs.clear();
        self.bundles.clear();
    }
}

/// The control file governing this catalog, chosen across both generations.
enum Control {
    None,
    Broken { file: &'static str, problem: String },
    Parsed { table: toml::Table },
}

/// The two malformed minimum contracts, separate from an older engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogMinReason {
    ExpectedString,
    InvalidSemver,
}

impl std::fmt::Display for CatalogMinReason {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::ExpectedString => "expected-string",
            Self::InvalidSemver => "invalid-semver",
        })
    }
}

fn minimum(control: &Control) -> Result<()> {
    use crate::update_feed::{VersionRelation, precedence};

    let Control::Parsed { table } = control else {
        return Ok(());
    };
    let Some(value) = table.get("min_kendex") else {
        return Ok(());
    };
    let engine = env!("CARGO_PKG_VERSION");
    let min = value.as_str().ok_or_else(|| CoreError::CatalogMinInvalid {
        min: match value {
            toml::Value::String(_) => unreachable!("as_str accepts strings"),
            toml::Value::Integer(_) => "integer",
            toml::Value::Float(_) => "float",
            toml::Value::Boolean(_) => "boolean",
            toml::Value::Datetime(_) => "datetime",
            toml::Value::Array(_) => "array",
            toml::Value::Table(_) => "table",
        }
        .to_owned(),
        engine,
        reason: CatalogMinReason::ExpectedString,
    })?;
    let relation = precedence("catalog minimum", min, "engine", engine).map_err(|_| {
        CoreError::CatalogMinInvalid {
            min: min.to_owned(),
            engine,
            reason: CatalogMinReason::InvalidSemver,
        }
    })?;
    match relation {
        VersionRelation::Newer => Err(CoreError::CatalogNeedsEngine {
            min: min.to_owned(),
            engine,
        }),
        VersionRelation::Older | VersionRelation::Current => Ok(()),
    }
}

/// Check the subscription resolutions and item/bundle pins before a scope
/// renders. Other source failures remain the existing reader's decision.
pub fn check_catalog_compatibility(
    env: &crate::env::Env,
    scope: &crate::model::Scope,
    manifest: &crate::manifest::Manifest,
) -> Result<()> {
    let mut readings: BTreeSet<(&str, Option<&str>)> = manifest
        .sources
        .keys()
        .map(|name| (name.as_str(), None))
        .collect();
    for kind in ItemKind::ALL {
        readings.extend(
            manifest
                .declared(kind)
                .values()
                .map(|decl| (decl.source.as_str(), decl.rev.as_deref())),
        );
    }
    readings.extend(
        manifest
            .bundles
            .values()
            .map(|decl| (decl.source.as_str(), decl.rev.as_deref())),
    );
    for (source, rev) in readings {
        let Ok(super::SourceState::Ready(ready)) =
            super::resolve_at(env, scope, source, manifest, rev)
        else {
            continue;
        };
        let verdict = SealedSource::open(&ready.root)
            .and_then(|sealed| control_file(&sealed))
            .and_then(|control| minimum(&control));
        if let Err(error) = verdict
            && error.is_catalog_compatibility()
        {
            return Err(error);
        }
    }
    Ok(())
}

/// Read the catalog's layout and mapping tables — and, when neither a
/// registry nor a control file declares the layout, run the search table.
/// `display` names a one-skill repo whose SKILL.md does not name itself:
/// pass the repository leaf, since the store directory is a commit id.
pub fn source_config(sealed: &SealedSource, display: &str) -> Result<SourceConfig> {
    let control = control_file(sealed)?;
    minimum(&control)?;
    let mut config = SourceConfig {
        agent_dirs: vec!["agents".to_owned()],
        skill_dirs: vec!["skills".to_owned()],
        plugin_registry: plugin_registry::read(sealed)?,
        ..SourceConfig::default()
    };
    match control {
        Control::None => {}
        Control::Broken { file, problem } => match config.plugin_registry.is_some() {
            // The registry outranks the control file, so its breakage is a
            // finding rather than the whole source's verdict.
            true => config.config_findings.push(CatalogFinding::new(
                file,
                format!("this catalog's own config is not readable TOML — {problem}"),
                "fix the TOML, or delete the file",
            )),
            false => config.unusable(
                file,
                format!("this catalog's own config is not readable TOML — {problem}"),
                "fix the TOML, or delete the file to have the layout discovered",
            ),
        },
        Control::Parsed { table } => {
            // A parsed control file declares kendex's layout: the fixed kind
            // dirs govern, `[catalog]` overriding which ones, and the search
            // table stays out — discovery exists for repos that never
            // declared anything.
            config.mode = CatalogMode::Explicit;
            read_agent_prompt_prefix(&mut config, &table);
            if config.mode != CatalogMode::Unusable {
                read_tables(&mut config, &table);
            }
            if config.mode != CatalogMode::Unusable {
                read_role_policy(&mut config, &table);
            }
            // An unusable catalog answers for nothing, retirements included.
            if config.mode != CatalogMode::Unusable {
                read_retired(&mut config, &table);
            }
        }
    }
    if config.plugin_registry.is_some() && config.mode != CatalogMode::Unusable {
        config.mode = CatalogMode::PluginRegistry;
    }
    if config.mode == CatalogMode::Discovered {
        config.discovery = discover::discover(sealed, display)?;
    }
    Ok(config)
}

/// The catalog behind one resolved source, told apart by its provenance. The
/// reserved local source is kendex's own authored area — adopt and fork lay it
/// out in kendex's fixed dirs, so it is an explicit catalog even with no marker
/// file, and its hooks, commands and MCP servers resolve by name the way a
/// discovered third-party repo's never do.
pub fn source_config_for(sealed: &SealedSource, provenance: &str) -> Result<SourceConfig> {
    // A path source's identity is spelled from its declaration, whose leaf
    // is `.` for the declaring root; what names its one skill is the
    // directory it resolved to, which the sealed root is.
    let root = sealed.root().display().to_string();
    let display = match crate::source::is_path_identity(provenance) {
        true => crate::source::repo_leaf(&root),
        false => crate::source::repo_leaf(provenance),
    };
    let mut config = source_config(sealed, display)?;
    config.provenance = provenance.to_owned();
    // The reserved sources share one shape — `skills/<name>` under the
    // root — so both read explicitly rather than by discovery.
    if (provenance == crate::manifest::LOCAL_SOURCE_NAME
        || provenance == crate::manifest::INPLACE_SOURCE_NAME)
        && config.mode == CatalogMode::Discovered
    {
        config.mode = CatalogMode::Explicit;
    }
    Ok(config)
}

/// The file that governs a catalog, when it carries one.
fn control_file(sealed: &SealedSource) -> Result<Control> {
    let file = crate::manifest::MANIFEST_FILE;
    let Some(text) = sealed.read_if_exists(&sealed.root().join(file))? else {
        return Ok(Control::None);
    };
    match text.parse::<toml::Table>() {
        Ok(table) => Ok(Control::Parsed { table }),
        Err(problem) => Ok(Control::Broken {
            file,
            problem: problem.to_string(),
        }),
    }
}

fn read_agent_prompt_prefix(config: &mut SourceConfig, table: &toml::Table) {
    if let Some(value) = table.get("agent-prompt-prefix") {
        let Some(prefix) = value.as_str() else {
            config.unusable(
                crate::manifest::MANIFEST_FILE,
                "`agent-prompt-prefix` is not a string".to_owned(),
                "write the agent prompt prefix as a string, or remove the key",
            );
            return;
        };
        config.agent_prompt_prefix = Some(prefix.to_owned());
    }
}

fn read_tables(config: &mut SourceConfig, table: &toml::Table) {
    match table.get("catalog") {
        None => {}
        Some(toml::Value::Table(catalog)) => {
            for key in ["agents", "skills"] {
                let Some(value) = catalog.get(key) else {
                    continue;
                };
                let Some(list) = string_list(Some(value)) else {
                    config.unusable(
                        crate::manifest::MANIFEST_FILE,
                        format!("`[catalog] {key}` is not a list of directory names"),
                        "write it as an array of strings, or remove the key",
                    );
                    return;
                };
                match key {
                    "agents" => config.agent_dirs = list,
                    _ => config.skill_dirs = list,
                }
            }
        }
        Some(_) => {
            config.unusable(
                crate::manifest::MANIFEST_FILE,
                "`catalog` is not a table".to_owned(),
                "write `[catalog]` with `skills`/`agents` arrays, or remove it",
            );
            return;
        }
    }
    match table.get("marketplace") {
        None => {}
        Some(value) => match value.clone().try_into::<MarketplaceMeta>() {
            Ok(meta) => config.marketplace = Some(meta.capped()),
            // Metadata never gates installs, so bad metadata is a finding
            // and the catalog keeps working without it.
            Err(problem) => config.config_findings.push(CatalogFinding::new(
                crate::manifest::MANIFEST_FILE,
                format!("`[marketplace]` could not be read — {problem}"),
                "write string fields (name, description, author, license, homepage) and a string list `tags`",
            )),
        },
    }
    // A set whose body will not read is dropped and reported, and everything
    // else the catalog offers still installs. What it costs on the removal
    // side is what `hides_content` above says.
    let declared = bundles::declared(table);
    config.bundles = declared.offered;
    // A plugin-registry catalog's plugins are its sets and this table is
    // dead weight nothing reads, so a body in it is reported and recorded
    // nowhere: what is not in the map cannot be read as this source hiding
    // content, or as a set an install would refuse.
    let offers_them = config.plugin_registry.is_none();
    for (name, problem) in declared.unreadable {
        let finding = CatalogFinding::new(
            crate::manifest::MANIFEST_FILE,
            problem.problem.clone(),
            problem.fix,
        );
        match offers_them {
            true => {
                config.config_findings.push(finding.breaking());
                config.unreadable_bundles.insert(name, problem.problem);
            }
            false => config.config_findings.push(finding),
        }
    }
    // The table itself, when no set in it could even be named.
    if let Some(problem) = declared.table {
        let finding = CatalogFinding::new(
            crate::manifest::MANIFEST_FILE,
            problem.problem.clone(),
            problem.fix,
        );
        match offers_them {
            true => {
                config.config_findings.push(finding.breaking());
                config.unreadable_bundle_table = Some(problem.problem);
            }
            false => config.config_findings.push(finding),
        }
    }
    if let Some(mapping) = table.get("agent-skills").and_then(|t| t.as_table()) {
        for (agent, skills) in mapping {
            if let Some(list) = string_list(Some(skills)) {
                config.agent_skills.insert(agent.clone(), list);
            }
        }
    }
    if let Some(mapping) = table.get("role-skills").and_then(|t| t.as_table()) {
        for (role, skills) in mapping {
            if let Some(list) = string_list(Some(skills)) {
                config.role_skills.insert(role.clone(), list);
            }
        }
    }
    if let Some(frontmatter) = table.get("agent-frontmatter").and_then(|t| t.as_table()) {
        for (harness, agents) in frontmatter {
            let Some(agents) = agents.as_table() else {
                continue;
            };
            let mut per_agent = BTreeMap::new();
            for (agent, overrides) in agents {
                if let Ok(parsed) = overrides.clone().try_into() {
                    per_agent.insert(agent.clone(), parsed);
                }
            }
            config.frontmatter.insert(harness.clone(), per_agent);
        }
    }
}

/// A malformed `[role-policy]` makes the catalog unusable because rendering
/// without it could drop restrictions the author intended.
fn read_role_policy(config: &mut SourceConfig, table: &toml::Table) {
    let Some(value) = table.get("role-policy") else {
        return;
    };
    match crate::render::agent::RolePolicy::parse(value) {
        Ok(policy) => config.role_policy = Some(policy),
        Err(problem) => config.unusable(
            crate::manifest::MANIFEST_FILE,
            problem,
            "write `[role-policy.<claude|opencode|pi>.<role>]` tables with `deny-tools` and, for pi, `allowed-subagents` string lists",
        ),
    }
}

/// `[retired]`: one table per kind, keyed as a manifest declares that kind,
/// naming each retired item with its migration line, and `[retired.bundles]`
/// naming each retired set the same way. A table that will not
/// read retires nothing and is a finding: a consumer still declaring the
/// item has it installed where the catalog carries it, and refused, which
/// removes nothing, where it does not.
fn read_retired(config: &mut SourceConfig, table: &toml::Table) {
    let Some(retired) = table.get("retired") else {
        return;
    };
    let lines = |names: &toml::Value| -> Option<BTreeMap<String, String>> {
        let lines = names.as_table()?.iter();
        lines
            .map(|(name, line)| Some((name.clone(), line.as_str()?.to_owned())))
            .collect()
    };
    let (mut read, mut sets) = (BTreeMap::new(), BTreeMap::new());
    let whole = retired.as_table().is_some_and(|kinds| {
        kinds.iter().all(|(key, names)| {
            let Some(lines) = lines(names) else {
                return false;
            };
            if key == bundles::BUNDLES {
                sets.extend(lines);
                return true;
            }
            let kind = ItemKind::ALL
                .into_iter()
                .find(|kind| *kind != ItemKind::Plugin && format!("{}s", kind.name()) == *key);
            let Some(kind) = kind else {
                return false;
            };
            read.extend(lines.into_iter().map(|(name, line)| ((kind, name), line)));
            true
        })
    });
    match whole {
        true => (config.retired, config.retired_bundles) = (read, sets),
        false => config.config_findings.push(CatalogFinding::new(
            crate::manifest::MANIFEST_FILE,
            "`[retired]` could not be read, so it retires nothing",
            "write one table per kind, such as `[retired.hooks]`, mapping each retired name to a migration string",
        )),
    }
}

/// A list of strings and nothing else — a member of any other type makes
/// the whole value unreadable rather than a shorter list.
pub(crate) fn string_list(value: Option<&toml::Value>) -> Option<Vec<String>> {
    let list = value?.as_array()?;
    list.iter().map(|v| v.as_str().map(str::to_owned)).collect()
}

pub fn find_item(
    sealed: &SealedSource,
    config: &SourceConfig,
    kind: ItemKind,
    name: &str,
) -> Option<PathBuf> {
    let name = if kind == ItemKind::Agent {
        agent_names::resolve(name, &config.provenance)
    } else {
        name
    };
    // A name that cannot be a file is not on offer, whoever asks — a bundle
    // member or a dependency is not checked anywhere else.
    if crate::names::item_problem(name).is_some() {
        return None;
    }
    if config.mode == CatalogMode::Unusable {
        return None;
    }
    if let Some(registry) = &config.plugin_registry {
        return catalog::find(sealed, registry, kind, name);
    }
    let root = sealed.root();
    match kind {
        ItemKind::Skill => match config.mode {
            CatalogMode::Explicit => config
                .skill_dirs
                .iter()
                .map(|d| root.join(d).join(name))
                .find(|p| sealed.is_file(&p.join("SKILL.md"))),
            _ => config
                .discovery
                .skills
                .iter()
                .find(|skill| skill.name == name)
                .map(|skill| match skill.rel.as_os_str().is_empty() {
                    true => root.to_path_buf(),
                    false => root.join(&skill.rel),
                }),
        },
        ItemKind::Agent => config
            .agent_dirs
            .iter()
            .map(|d| root.join(d).join(format!("{name}.md")))
            .find(|p| sealed.is_file(p)),
        // Executable kinds resolve only where the catalog declared kendex's
        // layout, the same gate `list_items` applies. Without it a discovered
        // repo — one the About report says offers no hooks — would still hand
        // over and run `hooks/<name>.sh` when asked for it by name, the exact
        // "executable content is never guessed into existence" rule §5.6 sets.
        ItemKind::Hook | ItemKind::Command | ItemKind::McpServer | ItemKind::OutputStyle
            if config.mode == CatalogMode::Explicit =>
        {
            let (dir, ext) = super::layout::fixed_kind_dir(kind);
            catalog_file(sealed, dir, &format!("{name}.{ext}"))
        }
        ItemKind::Hook | ItemKind::Command | ItemKind::McpServer | ItemKind::OutputStyle => None,
        // A declared Pi package resolves like update-pi resolves it: the
        // literal directory, else whichever directory's package.json
        // registers the name — kendex's own catalog shelves scoped names
        // in short directories. Without this, every declared Pi package
        // reads as "not offered" the moment it is declared.
        ItemKind::PiExtension => {
            let base = root.join("pi-extensions");
            let literal = base.join(name);
            if sealed.is_file(&literal.join("package.json")) {
                return Some(literal);
            }
            crate::pi_ext::find_by_package_name(sealed, name)
                .ok()
                .flatten()
        }
        ItemKind::Plugin => None,
    }
}

fn catalog_file(sealed: &SealedSource, dir: &str, file: &str) -> Option<PathBuf> {
    let path = sealed.root().join(dir).join(file);
    sealed.is_file(&path).then_some(path)
}

/// What a catalog offers of one kind: the names its surfaces draw rows for,
/// its `add --all` adds, and its place resolution picks a source by. A
/// directory that will not list contributes none, and its readable siblings
/// still contribute theirs. Nothing deciding what a write would destroy asks
/// this — what a slot already holds is read off the disk, not off a listing
/// whose job is what the source offers.
pub fn list_items(sealed: &SealedSource, config: &SourceConfig, kind: ItemKind) -> Vec<String> {
    if config.mode == CatalogMode::Unusable {
        return Vec::new();
    }
    if let Some(registry) = &config.plugin_registry {
        return catalog::items(sealed, registry, kind);
    }
    let mut names = Vec::new();
    match kind {
        ItemKind::Skill => match config.mode {
            CatalogMode::Explicit => {
                for dir in &config.skill_dirs {
                    names.extend(super::layout::flat_skills(sealed, dir));
                }
            }
            _ => names.extend(config.discovery.skills.iter().map(|s| s.name.clone())),
        },
        ItemKind::Agent => {
            for dir in &config.agent_dirs {
                names.extend(super::layout::agent_stems(sealed, dir));
            }
        }
        // Executable kinds are offered only where the catalog declared
        // kendex's layout — a `hooks/` folder in a repo that never declared
        // anything is repository tooling, not installable content.
        ItemKind::Hook | ItemKind::Command | ItemKind::McpServer | ItemKind::OutputStyle
            if config.mode == CatalogMode::Explicit =>
        {
            let (dir, ext) = super::layout::fixed_kind_dir(kind);
            names.extend(super::layout::file_stems(sealed, dir, ext));
        }
        _ => {}
    }
    names.sort();
    names.dedup();
    names
}
