use super::super::{cursor_sdk_spawn::apply_pin_to_cursor, NeutralConfigCategory};
use super::{drain_turn, scratch, select_view, spawn_with_sdk, CursorSdkClient};

const GROK_4_7_SDK_MODULE: &str = r#"const MODELS = [
  { id: "default", variants: [{ params: [], isDefault: true }] },
  { id: "grok-4.7", parameters: [
      { id: "context", values: [{ value: "256k" }, { value: "500k" }] },
      { id: "reasoning_effort", values: [
          { value: "low" }, { value: "medium" }, { value: "high" }, { value: "xhigh" }
        ] },
      { id: "fast", values: [{ value: "false" }, { value: "true" }] },
    ], variants: [{ params: [
        { id: "context", value: "256k" },
        { id: "reasoning_effort", value: "low" },
        { id: "fast", value: "false" },
      ], isDefault: true }] },
  { id: "grok-4.6", parameters: [
      { id: "effort", values: [{ value: "low" }, { value: "high" }] },
      { id: "fast", values: [{ value: "false" }, { value: "true" }] },
    ], variants: [{ params: [
        { id: "effort", value: "high" }, { id: "fast", value: "false" },
      ], isDefault: true }] },
];
function agent(agentId) {
  return { agentId, close() {}, async send(_input, { model } = {}) {
      const params = (model?.params ?? []).map((p) => `${p.id}=${p.value}`).join(" ");
      const messages = [
        { type: "status", status: "RUNNING" },
        { type: "assistant", message: {
          content: [{ type: "text", text: `sent[${model?.id}]: ${params}` }],
        } },
        { type: "status", status: "FINISHED" },
      ];
      return { async *stream() {
          for (const message of messages) {
            yield { agent_id: agentId, run_id: `run-${agentId}`, ...message };
          }
        }, async wait() { return { status: "finished" }; }, async cancel() {} };
    } };
}
export const Agent = {
  create() { return Promise.resolve(agent("agent-fake-1")); },
  resume(agentId) { return Promise.resolve(agent(agentId)); },
};
export const Cursor = { models: { async list() { return MODELS; } } };
"#;

fn with_grok(name: &str, f: impl FnOnce(&CursorSdkClient)) {
    let cwd = scratch(name);
    let module = scratch(&format!("{name}-sdk")).join("fake_cursor_sdk_grok_4_7.mjs");
    std::fs::write(&module, GROK_4_7_SDK_MODULE).expect("write grok 4.7 sdk module");
    let client = spawn_with_sdk(&cwd, &module, None, None);
    f(&client);
    client.core().shutdown();
}

#[test]
fn issue_1683_grok_4_7_model_mapping_table() {
    with_grok("issue-1683-set-model", |client| {
        client
            .set_model("grok-4.7|effort=high|fast=false")
            .expect("issue_1683_carried_over_effort_reaches_grok_4_7_reasoning_effort");
        assert_eq!(
            client.applied_model(),
            "grok-4.7|context=256k|reasoning_effort=high|fast=false"
        );
        client.core().begin_prompt("hi").expect("begin prompt");
        let joined = format!("{:?}", drain_turn(client));
        assert!(
            joined.contains("sent[grok-4.7]: context=256k reasoning_effort=high fast=false"),
            "events: {joined}"
        );
    });

    with_grok("issue-1683-config", |client| {
        client.set_model("grok-4.7").expect("set grok 4.7");
        let options = client.config_options();
        let effort = options
            .iter()
            .find(|option| option.id == "reasoning_effort")
            .expect("issue_1683_grok_4_7_exposes_reasoning_effort_as_the_thought_level");
        assert_eq!(effort.category, Some(NeutralConfigCategory::ThoughtLevel));
        assert!(!options.iter().any(|option| option.id == "effort"));
        assert_eq!(
            select_view(client, "reasoning_effort").map(|(c, _)| c),
            Some("low".to_string())
        );
        let grok = client
            .model_catalog()
            .into_iter()
            .find(|model| model.id == "grok-4.7")
            .expect("grok 4.7 entry");
        assert_eq!(
            grok.efforts,
            ["low", "medium", "high", "xhigh"].map(String::from)
        );
    });

    with_grok("issue-1683-set-option", |client| {
        client.set_model("grok-4.7").expect("set grok 4.7");
        client
            .set_option("effort", "xhigh")
            .expect("issue_1683_effort_option_applies_to_reasoning_effort");
        assert_eq!(
            client.applied_model(),
            "grok-4.7|context=256k|reasoning_effort=xhigh|fast=false"
        );
        let err = client
            .set_option("effort", "bogus")
            .expect_err("bogus effort");
        assert!(err.contains("unknown effort value"), "error: {err}");
    });

    with_grok("issue-1683-normalize", |client| {
        client
            .set_model("grok-4.7|context=999k|bogus=1|fast=true")
            .expect(
                "issue_1683_unadvertised_or_invalid_params_are_dropped_and_defaults_fill_the_rest",
            );
        assert_eq!(
            client.applied_model(),
            "grok-4.7|context=256k|reasoning_effort=low|fast=true"
        );
    });

    with_grok("issue-1683-carry", |client| {
        client
            .set_model("grok-4.6|reasoning_effort=low|fast=false")
            .expect("issue_1683_reasoning_effort_carries_to_an_effort_model");
        assert_eq!(client.applied_model(), "grok-4.6|effort=low|fast=false");
    });

    with_grok("issue-1683-pin", |client| {
        assert_eq!(
            apply_pin_to_cursor(client, "grok-4.7|effort=high|fast=false"),
            None
        );
        assert_eq!(
            client.applied_model(),
            "grok-4.7|context=256k|reasoning_effort=high|fast=false"
        );
    });
}
