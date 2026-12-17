use super::{
    AvailableModel, HarnessModelPath, ModelCapacityEvidence, ModelListEvidence, PROTOCOL,
    RuntimeContext,
};
use crate::harness::models::{ModelRequest, ModelResolution, ResolutionContext, resolve_model};
use crate::model::HarnessId;
use std::collections::BTreeMap;

const GATEWAY: &str = "vercel-ai-gateway";
const PARENT: &str = "vercel-ai-gateway/google/gemini-4-neon";
const GPT: &str = "vercel-ai-gateway/openai/gpt-6.2-sol";
const CLAUDE: &str = "vercel-ai-gateway/anthropic/claude-opus-4.5";
const ALIAS: &str = "gateway-alias/claude";

fn context() -> RuntimeContext {
    let models = [
        (PARENT, PARENT),
        (GPT, GPT),
        (CLAUDE, ALIAS),
        ("openai/gpt-6.2-sol", "openai/gpt-6.2-sol"),
    ];
    RuntimeContext {
        protocol: PROTOCOL.into(),
        harness: HarnessId::Pi,
        account: "fixture-account".into(),
        host: "fixture-host".into(),
        providers: vec![GATEWAY.into(), "openai".into()],
        current_provider: Some(GATEWAY.into()),
        models: ModelListEvidence::Complete {
            source: "fixture:list".into(),
            account: "fixture-account".into(),
            host: "fixture-host".into(),
            models: models
                .iter()
                .map(|(selector, native)| {
                    let (provider, id) = selector.split_once('/').unwrap();
                    AvailableModel {
                        provider: provider.into(),
                        id: id.into(),
                        native_selector: Some((*native).into()),
                        allowed: true,
                        chat: true,
                        is_default: false,
                    }
                })
                .collect(),
        },
        default: HarnessModelPath::ObservedSessionOrDefault {
            selector: PARENT.into(),
            provider: Some(GATEWAY.into()),
            id: Some("google/gemini-4-neon".into()),
            account: "fixture-account".into(),
            host: "fixture-host".into(),
            source: "fixture:parent".into(),
        },
        capacity: models
            .iter()
            .map(|(_, native)| ModelCapacityEvidence::Known {
                selector: (*native).into(),
                account: "fixture-account".into(),
                host: "fixture-host".into(),
                source: "fixture:capacity".into(),
                context_window: Some(1000),
            })
            .collect(),
        rejected: vec![],
        selector_observation: None,
    }
}

fn resolve(request: &str, context: &RuntimeContext) -> ModelResolution {
    resolve_model(
        &ModelRequest::parse(request).unwrap(),
        ResolutionContext::Runtime(context),
        &BTreeMap::new(),
    )
}

#[test]
fn copilot_launch_skips_denied_members_and_refuses_a_denied_override() {
    let mut context = context();
    context.harness = HarnessId::Copilot;
    context.providers = vec!["github-copilot".into()];
    context.current_provider = Some("github-copilot".into());
    context.capacity.clear();
    context.default = HarnessModelPath::NativeDefault;
    let ModelListEvidence::Complete { models, .. } = &mut context.models else {
        unreachable!()
    };
    *models = [
        ("gpt-8-sol", false),
        ("gpt-7-sol", true),
        ("gpt-9-astra", true),
    ]
    .into_iter()
    .map(|(id, allowed)| AvailableModel {
        provider: "github-copilot".into(),
        id: id.into(),
        native_selector: None,
        allowed,
        chat: true,
        is_default: false,
    })
    .collect();
    let request = ModelRequest::Class {
        class: super::ModelClass::Standard,
    };
    let mode = || ResolutionContext::ExplicitLaunch(&context);
    let discovered = resolve_model(&request, mode(), &BTreeMap::new());
    assert!(
        matches!(discovered, ModelResolution::Selected { selection, .. }
        if selection.native_selector == "gpt-7-sol")
    );
    let overrides = BTreeMap::from([("standard".into(), "github-copilot/gpt-8-sol".into())]);
    let pinned = resolve_model(&request, mode(), &overrides);
    assert!(matches!(pinned, ModelResolution::Refused { code, .. } if code == "model-unavailable"));
}

#[test]
fn pi_class_retains_the_parent_when_other_makers_have_members() {
    let mut context = context();
    for missing_registry_parent_fields in [false, true] {
        if missing_registry_parent_fields {
            let HarnessModelPath::ObservedSessionOrDefault { provider, id, .. } =
                &mut context.default
            else {
                unreachable!()
            };
            *provider = None;
            *id = None;
            context.current_provider = None;
        }
        let result = resolve("standard", &context);
        assert!(
            matches!(&result, ModelResolution::HarnessDefault { path, .. } if path.selector() == Some(PARENT))
        );
        assert!(
            result
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.code == "class-maker-unavailable")
        );
    }
    let explicit = resolve(GPT, &context);
    assert!(
        matches!(explicit, ModelResolution::Selected { selection, .. } if selection.native_selector == GPT)
    );
}

#[test]
fn pi_rejections_cover_exact_alias_and_inherited_selectors() {
    for (request, selector, rule, unread_list) in [
        (GPT, GPT, "vercel-ai-gateway/openai/*", true),
        (ALIAS, CLAUDE, "vercel-ai-gateway/anthropic/*", false),
        ("inherit", PARENT, PARENT, true),
        ("standard", PARENT, PARENT, false),
        (
            "vercel-ai-gateway/anthropic/claude-haiku-4.5",
            "vercel-ai-gateway/anthropic/claude-haiku-4.5",
            "vercel-ai-gateway/anthropic/*",
            false,
        ),
    ] {
        let mut context = context();
        context.rejected.push(rule.into());
        if unread_list {
            context.models = ModelListEvidence::Failed {
                source: "fixture:list".into(),
                cause: "unread".into(),
            };
        }
        let result = resolve(request, &context);
        assert!(
            matches!(&result, ModelResolution::Refused { code, .. } if code == "model-unavailable")
        );
        let diagnostic = result
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.code == "model-rejected")
            .expect(request);
        assert_eq!(diagnostic.source.as_deref(), Some("runtime:rejected"));
        assert_eq!(
            diagnostic.cause.as_deref(),
            Some(format!("selector={selector} rejected={rule}").as_str())
        );
    }
}

#[test]
fn pi_class_override_cannot_select_a_rejected_registry_alias() {
    let mut context = context();
    let rule = "vercel-ai-gateway/anthropic/*";
    context.rejected.push(rule.into());
    let request = ModelRequest::parse("standard").unwrap();
    let overrides = BTreeMap::from([("standard".into(), ALIAS.into())]);
    let result = resolve_model(&request, ResolutionContext::Runtime(&context), &overrides);
    assert!(
        matches!(&result, ModelResolution::Refused { code, .. } if code == "model-unavailable")
    );
    assert!(result.diagnostics().iter().any(|diagnostic| {
        diagnostic.code == "model-rejected"
            && diagnostic.cause.as_deref()
                == Some(format!("selector={CLAUDE} rejected={rule}").as_str())
    }));
}
