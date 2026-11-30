//! What a scope's settings amount to, per skill: the keys a skill's
//! template declares, what each one says it is for, its default, and
//! where the consumer's file currently stands on it.
//!
//! A skill is in exactly one of four states here, and none of them is
//! silence. It ships no template; its template could not be read at all
//! (the source has not arrived, the skill is switched off, the source no
//! longer carries it); the strict reader refused the template; or it has
//! rows. The third is the one worth being careful about: seeding is
//! lenient, so a template the strict reader refuses may well have seeded
//! keys into the file anyway — "invalid" never means "nothing is there".
//!
//! Global scope has no settings file at all, and says so as an answer
//! rather than an empty list, so a reader's "does this place have
//! settings" resolves to false instead of staying unasked.
//!
//! Which skills are installed here, and which of them ship a template, is
//! the closure's answer and comes through the engine's one entry point
//! for it ([`crate::engine::settings_templates`]). Everything after that —
//! parsing a template strictly, and saying where the consumer's file
//! stands on each key — is this module's, and none of it is planning.
//! [`set_setting`] checks one value against these rows and writes through
//! the engine's plan, never a write of its own.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::base::Base;
use crate::env::Env;
use crate::error::Result;
use crate::model::Scope;
use crate::settings_compare::{Answer, Layer};
use crate::settings_file::{Current, Site, current_of, sites};
use crate::settings_secret::{ContestedKey, SecretRow, SecretsRead, SecretsView};
use crate::settings_template::{TemplateFinding, TemplateSource, read, values_line};

/// One skill's settings, in whichever of the four states it is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum SkillTemplate {
    /// This skill declares no settings.
    NoTemplate,
    /// Its template is out of reach here — a source that has not arrived,
    /// a skill switched off, a source that does not carry it.
    Unreadable { reason: String },
    /// The template does not hold to the authoring contract. Seeding is
    /// lenient and may have seeded keys from it regardless, so this says
    /// nothing about what the settings file contains.
    Invalid { findings: Vec<TemplateFinding> },
    /// The template reads. Either list may be empty and both are shown:
    /// a package declaring only credentials has settings to configure
    /// here, and a section that appeared only for public keys would hide
    /// it.
    Rows {
        rows: Vec<SettingsRow>,
        secrets: Vec<SecretRow>,
    },
}

/// One key a skill declares, and where the consumer's file stands on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsRow {
    pub key: String,
    /// The template's comment block, `#` markers stripped — what the
    /// author wrote to explain the key.
    pub explainer: Vec<String>,
    pub default: String,
    /// The values the template's `# values:` line lists, in the order it
    /// offers them. Empty where the key declares none, which is the key
    /// whose value a person types.
    pub values: Vec<String>,
    /// Only a [`Current::Value`] is comparable with `default`; the other
    /// two say what is in the way instead.
    pub current: Current,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillSettings {
    pub skill: String,
    pub template: SkillTemplate,
}

/// Everything one place's settings view needs, read together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSettings {
    /// Whether this place has a settings file at all. Global never does —
    /// skills seed on a project install alone — and false with no skills
    /// is the whole answer for it, never "not asked yet".
    pub applies: bool,
    /// One entry per skill this place installs, by name.
    pub skills: Vec<SkillSettings>,
    /// What the settings file is called — the file every public value on
    /// this page is written to, named once here so a page saying where a
    /// value goes does not hold a second copy of the name.
    pub file: String,
    /// The settings file as it was when these rows were read. An edit
    /// written from them carries it back, and a file that moved in
    /// between is refused rather than overwritten.
    pub base: Base,
    /// Where this place keeps credentials, and what the private file was
    /// when the secret rows were read. `None` outside a project: a
    /// private file is a project's, and a global install has none — which
    /// is a different answer from a project whose file could not be
    /// written, and never reads as one.
    pub secrets: Option<SecretsView>,
    /// Keys the installed packages disagree about, one declaring a
    /// setting where another declares a credential. Neither route offers
    /// them and both refuse them, so they are reported here rather than
    /// shown as a field with no safe destination.
    pub contested: Vec<ContestedKey>,
}

/// Read one place's settings: what every installed skill declares, what
/// the file currently says about each key, and where each declared
/// credential stands in this project's private file.
/// The project's own private file is the destination; `want` reads the
/// same place against another file instead, which is how a person sees
/// what choosing one would mean before they save it.
pub fn scope_settings(env: &Env, scope: &Scope, want: Option<&str>) -> Result<ScopeSettings> {
    let scope = &scope.canonical();
    let Scope::Project { root } = scope else {
        return Ok(ScopeSettings {
            applies: false,
            skills: Vec::new(),
            file: crate::settings_seed::SETTINGS_FILE.to_owned(),
            base: Base::absent(),
            secrets: None,
            contested: Vec::new(),
        });
    };
    let current = crate::fs::read_if_exists(&crate::settings_seed::settings_file_path(root))?;
    let sites = current.as_deref().map(sites).unwrap_or_default();
    let templates = crate::engine::settings_templates(env, scope)?;
    let contested = crate::settings_secret::contested(&templates);
    let private = crate::settings_secret::read(root, current.as_deref(), want)?;
    Ok(ScopeSettings {
        applies: true,
        skills: templates
            .into_iter()
            .map(|(skill, source)| SkillSettings {
                template: template_of(&skill, &source, &sites, &private, &contested),
                skill,
            })
            .collect(),
        file: crate::settings_seed::SETTINGS_FILE.to_owned(),
        base: current.as_deref().map_or_else(Base::absent, Base::of),
        secrets: Some(private.view),
        contested,
    })
}

/// What [`set_setting`] wrote to, and what the project's own files hand
/// the loaders for the key once it had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingSet {
    pub file: std::path::PathBuf,
    /// The value and the layer it comes from, read as
    /// [`crate::settings_compare`] reads every key. A higher layer that
    /// assigns the key keeps answering for it, so this can differ from the
    /// value written.
    pub read: (Answer, Layer),
}

/// Why [`set_setting`] wrote nothing, or could not read its value back.
#[derive(Debug, thiserror::Error)]
pub enum SetRefusal {
    /// Read before the write: a key whose answer cannot be read now could
    /// not be read back either, and a template whose declarations are
    /// unknown may declare it as a credential.
    #[error("{key} cannot be read in this project, so nothing was written — {problem}")]
    Unread { key: String, problem: String },
    #[error(
        "{key} cannot take this value, so nothing was written — {skill} takes one of {}",
        values.join(", ")
    )]
    NotListed {
        key: String,
        skill: String,
        values: Vec<String>,
    },
    /// The plan refused a key no package here declares as a setting, and
    /// one here declares it private: the refusal names where it goes.
    #[error(
        "{key} is a credential or private value a package here declares, so it goes in the private env file and never in kendex.settings.toml; nothing was written"
    )]
    Credential { key: String },
    #[error("{key} was written to {file}, but it could not be read back — {problem}")]
    ReadBack {
        key: String,
        file: std::path::PathBuf,
        problem: String,
    },
    /// The plan or its write refused, and nothing was written.
    #[error(transparent)]
    Write(#[from] crate::error::CoreError),
}

/// Write one `[env]` key into a project's `kendex.settings.toml`, then
/// read it back through the loaders' layers.
///
/// The plan decides what a save from the app decides — that a package
/// installed here declares the key, that no other one contests it, which
/// declaration owns it, and that the loaders read the value — and writes
/// this key alone ([`crate::engine::PlanOptions::single_setting`]). Its
/// other work is left out: reconciling the rest of the scope is
/// `kendex apply`'s. The one rule added here is a declaring package's
/// `# values:` line.
pub fn set_setting(
    env: &Env,
    scope: &Scope,
    key: &str,
    value: &str,
) -> std::result::Result<SettingSet, SetRefusal> {
    use crate::error::CoreError;
    use crate::settings_compare::{KeyRead, answer_of};
    use crate::settings_file::{SettingsRefusal, SuppliedSetting};
    let scope = scope.canonical();
    let Scope::Project { root } = &scope else {
        // The plan's own refusal at global scope, where no template
        // declares a setting.
        return Err(SetRefusal::Write(
            SettingsRefusal::NotDeclaredHere {
                key: key.to_owned(),
            }
            .into(),
        ));
    };
    let unread = |problem: String| SetRefusal::Unread {
        key: key.to_owned(),
        problem,
    };
    let before = answer_of(env, root, key).map_err(|reason| unread(reason.to_string()))?;
    let settings = scope_settings(env, &scope, None).map_err(|error| unread(error.to_string()))?;
    for skill in &settings.skills {
        let SkillTemplate::Rows { rows, .. } = &skill.template else {
            continue;
        };
        if let Some(row) = rows.iter().find(|row| {
            row.key == key && !row.values.is_empty() && !row.values.iter().any(|one| one == value)
        }) {
            return Err(SetRefusal::NotListed {
                key: key.to_owned(),
                skill: skill.skill.clone(),
                values: row.values.clone(),
            });
        }
    }
    let options = crate::engine::PlanOptions {
        single_setting: Some(SuppliedSetting {
            key: key.to_owned(),
            value: value.to_owned(),
        }),
        ..crate::engine::PlanOptions::locked()
    };
    let mut plan = crate::engine::plan_apply(env, &scope, &options)
        .map_err(|error| match (error, &before) {
            (
                CoreError::SettingsRefused(SettingsRefusal::NotDeclaredHere { key }),
                KeyRead::Private,
            ) => SetRefusal::Credential { key },
            (error, _) => SetRefusal::Write(error),
        })?
        .plan;
    let file = crate::settings_seed::settings_file_path(root);
    plan.ops.retain(
        |planned| matches!(&planned.op, crate::apply::Op::WriteFile { path, .. } if *path == file),
    );
    if plan.is_empty() {
        // An empty plan is no proof the plan read the key: a project with
        // no kendex.toml plans nothing and refuses nothing. Only a key the
        // project reads as a setting can already hold the value.
        match before {
            KeyRead::Public(..) => {}
            KeyRead::Private => {
                return Err(SetRefusal::Credential {
                    key: key.to_owned(),
                });
            }
            KeyRead::Undeclared => {
                return Err(SetRefusal::Write(
                    SettingsRefusal::NotDeclaredHere {
                        key: key.to_owned(),
                    }
                    .into(),
                ));
            }
        }
    } else {
        crate::apply::execute(env, &plan)?;
    }
    let read_back = |problem: String| SetRefusal::ReadBack {
        key: key.to_owned(),
        file: file.clone(),
        problem,
    };
    let read = match answer_of(env, root, key) {
        Ok(KeyRead::Public(answer, layer)) => (answer, layer),
        Ok(KeyRead::Private | KeyRead::Undeclared) => {
            return Err(read_back(
                "no package installed here declares it as a setting any more".to_owned(),
            ));
        }
        Err(reason) => return Err(read_back(reason.to_string())),
    };
    Ok(SettingSet { file, read })
}

/// One skill's rows. A skill with settings of its own also shows the
/// private keys kendex declares itself, after its own credentials: those
/// keys have no package page of their own, and a person configuring a
/// package is where they look for what it reads. A key the skill declares
/// too is shown once, as the skill's.
fn template_of(
    skill: &str,
    source: &TemplateSource,
    sites: &[Site],
    private: &SecretsRead,
    contested: &[ContestedKey],
) -> SkillTemplate {
    let text = match source {
        TemplateSource::Absent => return SkillTemplate::NoTemplate,
        TemplateSource::Unreadable(reason) | TemplateSource::Inactive(reason) => {
            return SkillTemplate::Unreadable {
                reason: reason.clone(),
            };
        }
        TemplateSource::Text(text) => text,
    };
    let template = read(text);
    if !template.findings.is_empty() {
        return SkillTemplate::Invalid {
            findings: template.findings,
        };
    }
    // A contested key is offered by neither route. Dropped from both
    // lists rather than shown disabled under each: a field a person
    // cannot use is worth one line of explanation, which
    // `ScopeSettings::contested` carries, and two dead controls is worse
    // than none.
    let taken = |key: &str| contested.iter().any(|one| one.key == key);
    SkillTemplate::Rows {
        rows: template
            .entries
            .into_iter()
            .filter(|entry| !taken(&entry.key))
            .map(|entry| SettingsRow {
                current: current_of(sites, &entry.key),
                key: entry.key,
                // The values line is the grammar, not the author's
                // explanation: seeding copies it into the consumer's file
                // with the rest of the block, and a picker already
                // offering the values does not need the syntax that
                // declared them read out beside it.
                explainer: entry
                    .comment
                    .into_iter()
                    .filter(|said| values_line(said).is_none())
                    .collect(),
                default: entry.value,
                values: entry.values,
            })
            .collect(),
        secrets: {
            // kendex's own private keys show on every package page, after
            // the package's own: the Customize tab has no page of kendex's,
            // and a new one would hold a single field. Each key lives in one
            // private file, so every page shows the same answer, and a key
            // the package declares too shows once, as the package's.
            // Revisit when kendex declares a second private key, a person
            // reports the repeated keys as noise, or the app gains a
            // project-wide settings page.
            let own: Vec<_> = crate::settings_secret::own_declared()
                .into_iter()
                .map(|one| one.entry)
                .filter(|entry| {
                    !taken(&entry.key) && !template.secrets.iter().any(|mine| mine.key == entry.key)
                })
                .collect();
            let mut rows = private.rows(
                &template
                    .secrets
                    .into_iter()
                    .filter(|entry| !taken(&entry.key))
                    .collect::<Vec<_>>(),
                skill,
            );
            rows.extend(private.rows(&own, crate::settings_secret::KENDEX_OWNER));
            rows
        },
    }
}

#[cfg(test)]
mod tests;
