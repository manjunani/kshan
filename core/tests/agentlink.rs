//! Agent Link settings: off by default, and the switch round-trips through the exported API.

use camhub_core::agentlink::{agent_link_settings, set_agent_link_settings, AgentLinkSettings};

#[test]
fn defaults_off_and_switch_round_trips() {
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("CAMHUB_DATA_DIR", tmp.path());
    assert!(!agent_link_settings().unwrap().enabled, "default is off");
    set_agent_link_settings(AgentLinkSettings { enabled: true }).unwrap();
    assert!(agent_link_settings().unwrap().enabled);
    set_agent_link_settings(AgentLinkSettings::default()).unwrap();
    assert!(!agent_link_settings().unwrap().enabled);
}
