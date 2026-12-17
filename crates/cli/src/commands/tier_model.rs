//! The sole CLI bridge for model policy. JSON consumers print the response's
//! warning line once per session; selector-only legacy output is not proof of access.
use super::{CliResult, answer};
use clap::Args;
use kendex_core::engine::{AgentModelRequest, agent_model_request};
use kendex_core::env::Env;
use kendex_core::error::CoreError;
use kendex_core::harness::models::evidence::{
    PROTOCOL, ResolutionResponse, RuntimeContext, SelectorChange,
};
use kendex_core::harness::models::{
    ModelRequest, ModelResolution, ResolutionContext, TIERS, resolve_model,
};
use kendex_core::manifest::{MANIFEST_SCHEMA, manifest_path};
use kendex_core::model::{HarnessId, Scope};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct TierModelArgs {
    /// Native receiving harness
    harness: String,
    /// Legacy class rank, top first; selector-only output is not access evidence
    #[arg(conflicts_with_all = ["model", "agent", "runtime_context_stdin", "runtime_context_json", "launch"])]
    rank: Option<usize>,
    /// Model class, native family, exact pin or inherit; Claude needs no runtime context for a managed-launch alias
    #[arg(long, conflicts_with = "agent")]
    model: Option<String>,
    /// Resolve an explicit model selector for agent-runtime or second-opinion without account evidence
    #[arg(
        long,
        requires = "model",
        conflicts_with_all = ["runtime_context_stdin", "runtime_context_json", "discover_codex_models", "launch"]
    )]
    selector_hint: bool,
    /// Use the preferred table selector without reading project or personal model-class overrides
    #[arg(long, requires = "selector_hint")]
    table_only: bool,
    /// Native declared Claude agent identity at the child working directory
    #[arg(long)]
    agent: Option<String>,
    /// Read model-resolution-v1 runtime context from stdin
    #[arg(long, conflicts_with = "runtime_context_json")]
    runtime_context_stdin: bool,
    /// Argument-array alternative for native process APIs
    #[arg(long)]
    runtime_context_json: Option<String>,
    /// Replace supplied list evidence with local Codex model/list under this account
    #[arg(long)]
    discover_codex_models: bool,
    /// Resolve the lane model using the launch account's model list
    #[arg(long, requires = "model")]
    launch: bool,
    /// Prepared Codex app-server executable or its stdio relay
    #[arg(long, requires_all = ["launch", "discover_codex_models"])]
    codex_program: Option<PathBuf>,
    /// Argument of the prepared app-server command or its stdio relay
    #[arg(long, requires_all = ["launch", "discover_codex_models"], allow_hyphen_values = true)]
    codex_arg: Vec<String>,
    /// Tagged model-resolution-v1 response; the caller prints its warning once
    #[arg(long)]
    json: bool,
}

pub fn run(env: &Env, args: TierModelArgs) -> CliResult {
    let harness = HarnessId::parse(&args.harness)
        .ok_or_else(|| format!("unknown harness '{}'", args.harness))?;
    if args.selector_hint
        && let Some(model) = args.model.as_deref()
    {
        return run_selector_hint(env, harness, model, args.table_only, args.json);
    }
    let overrides = if args.launch {
        None
    } else {
        Some(read_class_overrides(env)?)
    };
    let mut unmanaged = false;
    let request = if let Some(rank) = args.rank {
        let row = rank
            .checked_sub(1)
            .and_then(|i| TIERS.get(i))
            .ok_or_else(|| format!("rank {rank} is not on the class ladder (1-{})", TIERS.len()))?;
        ModelRequest::Class { class: row.class }
    } else if let Some(identity) = args.agent.as_deref() {
        if harness != HarnessId::Claude {
            return Err("--agent requires claude".into());
        }
        let cwd = env
            .cwd()
            .ok_or("native agent lookup requires a working directory")?;
        match agent_model_request(env, cwd, harness, identity) {
            Ok(AgentModelRequest::Managed { request, .. }) => request,
            Ok(AgentModelRequest::Unmanaged) => {
                unmanaged = true;
                ModelRequest::Inherit
            }
            Err(cause) => {
                let request = ModelRequest::Inherit;
                let resolution = ModelResolution::Refused {
                    code: "agent-request-unreadable".into(),
                    diagnostics: vec![kendex_core::harness::models::Diagnostic {
                        code: "agent-request-unreadable".into(),
                        source: Some(identity.to_owned()),
                        cause: Some(cause),
                    }],
                };
                return emit(harness, request, resolution, None, args.json);
            }
        }
    } else if let Some(model) = args.model.as_deref() {
        ModelRequest::parse(model)?
    } else {
        return Err("supply a rank, --model or --agent".into());
    };
    let overrides = match overrides.map_or_else(|| read_class_overrides(env), Ok) {
        Err(CoreError::SchemaTooNew { path, found }) if args.launch => {
            let scope = if path == manifest_path(env, &Scope::Global) {
                "personal"
            } else {
                "project"
            };
            return emit(
                harness,
                request,
                manifest_schema_refusal(scope, found),
                None,
                args.json,
            );
        }
        answer => answer?,
    };
    resolve_request(env, args, harness, request, overrides, unmanaged)
}

fn resolve_request(
    env: &Env,
    args: TierModelArgs,
    harness: HarnessId,
    request: ModelRequest,
    overrides: BTreeMap<String, String>,
    unmanaged: bool,
) -> CliResult {
    let runtime_text = match args.runtime_context_json {
        Some(text) => Some(text),
        None if args.runtime_context_stdin => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            Some(text)
        }
        None => None,
    };
    let mut selector_change = None;
    let result = if let Some(text) = runtime_text {
        let mut context = RuntimeContext::decode(&text, harness)?;
        selector_change = context.selector_change();
        if args.discover_codex_models {
            discover_codex_models(
                env,
                &mut context,
                args.launch,
                args.codex_program.as_deref(),
                &args.codex_arg,
            )?;
        }
        if unmanaged {
            ModelResolution::Unmanaged
        } else {
            let mode = if args.launch {
                ResolutionContext::ExplicitLaunch(&context)
            } else {
                ResolutionContext::Runtime(&context)
            };
            resolve_model(&request, mode, &overrides)
        }
    } else if args.rank.is_some() {
        resolve_model(
            &request,
            ResolutionContext::SelectorHint(harness),
            &overrides,
        )
    } else if harness == HarnessId::Claude && args.model.is_some() && !args.launch {
        resolve_model(&request, ResolutionContext::ManagedClaudeLaunch, &overrides)
    } else {
        return Err(
            "runtime requests require --runtime-context-stdin or --runtime-context-json".into(),
        );
    };
    emit(harness, request, result, selector_change, args.json)
}

fn discover_codex_models(
    env: &Env,
    context: &mut RuntimeContext,
    launch: bool,
    program: Option<&Path>,
    words: &[String],
) -> CliResult {
    use kendex_core::harness::models::codex;
    if context.harness != HarnessId::Codex {
        return Err("--discover-codex-models requires codex".into());
    }
    let cwd = env
        .cwd()
        .ok_or("native model discovery requires a working directory")?;
    if launch {
        let default_words = ["app-server".into()];
        codex::collect_launch(
            context,
            program.unwrap_or(Path::new("codex")),
            cwd,
            if words.is_empty() {
                &default_words
            } else {
                words
            },
        );
    } else {
        context.models = codex::collect(context, cwd);
    }
    Ok(())
}

fn read_class_overrides(env: &Env) -> kendex_core::error::Result<BTreeMap<String, String>> {
    let scope = super::current_project(env)
        .map(|root| Scope::Project { root })
        .unwrap_or(Scope::Global);
    let manifest =
        kendex_core::manifest::load_current(&kendex_core::manifest::manifest_path(env, &scope))?
            .unwrap_or_default();
    kendex_core::manifest::model_class_overrides(env, &scope, &manifest)
}

fn manifest_schema_refusal(scope: &str, found: i64) -> ModelResolution {
    let code = "manifest-schema-too-new";
    ModelResolution::Refused {
        code: code.into(),
        diagnostics: vec![kendex_core::harness::models::Diagnostic {
            code: code.into(),
            source: Some(format!("{scope} manifest")),
            cause: Some(format!(
                "schema {found} requires a newer kendex (current schema {MANIFEST_SCHEMA})"
            )),
        }],
    }
}

fn run_selector_hint(
    env: &Env,
    harness: HarnessId,
    model: &str,
    table_only: bool,
    json: bool,
) -> CliResult {
    let request = ModelRequest::parse(model)?;
    let overrides = if table_only || request.class().is_none() {
        BTreeMap::new()
    } else {
        read_class_overrides(env)?
    };
    let resolution = resolve_model(
        &request,
        ResolutionContext::ExplicitSelectorHint(harness),
        &overrides,
    );
    emit(harness, request, resolution, None, json)
}

fn emit(
    harness: HarnessId,
    request: ModelRequest,
    resolution: ModelResolution,
    selector_change: Option<SelectorChange>,
    json: bool,
) -> CliResult {
    let refusal = match &resolution {
        ModelResolution::Refused { code, .. } => Some(code.clone()),
        _ => None,
    };
    let warning = resolution.warning(&request);
    if json {
        answer(&serde_json::to_string(&ResolutionResponse {
            protocol: PROTOCOL.into(),
            harness,
            request: request.clone(),
            resolution: resolution.clone(),
            warning,
            selector_change,
        })?);
    } else {
        if let Some(warning) = warning {
            crate::ui::warn(&warning);
        }
        let selector = match &resolution {
            ModelResolution::Selected { selection, .. } => Some(selection.native_selector.as_str()),
            ModelResolution::NativeAlias {
                native_selector, ..
            } => Some(native_selector.as_str()),
            ModelResolution::DeferredClass {
                native_selector, ..
            } => native_selector.as_deref(),
            ModelResolution::HarnessDefault { path, .. } => path.selector(),
            ModelResolution::Inherit
            | ModelResolution::Unmanaged
            | ModelResolution::Refused { .. } => None,
        };
        answer(selector.unwrap_or("inherit"));
    }
    if let Some(code) = refusal {
        return Err(format!(
            "model-resolution: refused={code} requested={} harness={}",
            request.selector(),
            harness.name()
        )
        .into());
    }
    Ok(())
}
