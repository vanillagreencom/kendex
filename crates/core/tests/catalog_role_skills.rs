//! What this repository's catalog assigns to an agent that a third-party
//! install selects. Which tracker an agent works with is the installing
//! project's choice, made in its own `[agent-skills]` rows, so no agent of
//! this catalog brings `github` or `linear` on its own, whatever its role.

use kendex_core::mapping::upstream_skills;
use kendex_core::model::ItemKind;
use kendex_core::render::agent::parse_source_agent;
use kendex_core::source::{find_item, list_items, source_config};
use kendex_core::source_read::SealedSource;

const PROVIDERS: [&str; 2] = ["github", "linear"];

#[test]
#[allow(clippy::unwrap_used)]
fn no_catalog_agent_selects_a_tracker_provider() {
    let sealed = SealedSource::open(&crate::test_util::checkout_root()).unwrap();
    let config = source_config(&sealed, "kendex").unwrap();
    let skills = list_items(&sealed, &config, ItemKind::Skill);
    // The catalog offers both, so an agent without them is the assignment's
    // answer and not a skill missing from the shelf.
    for provider in PROVIDERS {
        assert!(skills.iter().any(|skill| skill == provider), "{skills:?}");
    }
    let agents = list_items(&sealed, &config, ItemKind::Agent);
    // The analyst, engineer, manager and maintainer agents the tracker
    // assignment reached: a discovery that lost them would pass below.
    for required in [
        "frontend",
        "maintainer",
        "researcher",
        "rust",
        "scout",
        "tpm",
    ] {
        assert!(agents.iter().any(|agent| agent == required), "{agents:?}");
    }
    for name in &agents {
        let path = find_item(&sealed, &config, ItemKind::Agent, name).unwrap();
        let agent = parse_source_agent(&sealed.read_to_string(&path).unwrap()).unwrap();
        let assigned = upstream_skills(name, agent.role, &config, &skills);
        for provider in PROVIDERS {
            assert!(
                !assigned.iter().any(|skill| skill == provider),
                "{name}: {assigned:?}"
            );
        }
    }
}
