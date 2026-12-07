use std::path::Path;
use std::time::Duration;

use super::pi_rpc_client::PiRpcClient;

const TIMEOUT: Duration = Duration::from_secs(10);

fn spawn() -> PiRpcClient {
    spawn_with(&[])
}

fn spawn_with(extra: &[&str]) -> PiRpcClient {
    let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
    let args: Vec<_> = extra.iter().map(|a| (*a).to_string()).collect();
    PiRpcClient::spawn(
        &cwd.join("tests/fixtures/fake_pi_rpc.js"),
        &args,
        cwd,
        None,
        TIMEOUT,
    )
    .expect("spawn")
}

fn model_value(c: &PiRpcClient) -> String {
    match &c
        .config_options()
        .into_iter()
        .find(|o| o.id == "model")
        .expect("model")
        .kind
    {
        super::NeutralConfigKind::Select { current_value, .. } => current_value.clone(),
        _ => panic!("select"),
    }
}

#[test]
fn config_options_and_model_mutations_and_pi_issue_1279() {
    let client = spawn();
    assert_eq!(client.applied_model(), "fake-provider/fake-model");
    let options = client.config_options();
    assert_eq!(options.len(), 2);

    let model = options.iter().find(|o| o.id == "model").expect("model");
    assert!(matches!(
        model.category,
        Some(super::NeutralConfigCategory::Model)
    ));
    let super::NeutralConfigKind::Select { choices, .. } = &model.kind else {
        panic!("model must be select");
    };
    assert_eq!(choices.len(), 2);
    let values: Vec<_> = choices.iter().map(|c| c.value.as_str()).collect();
    assert!(values.contains(&"fake-provider/fake-model"));
    assert!(values.contains(&"fake-provider/fake-nonreasoning"));

    let thinking = options
        .iter()
        .find(|o| o.id == "thought_level")
        .expect("thought_level");
    assert!(matches!(
        thinking.category,
        Some(super::NeutralConfigCategory::ThoughtLevel)
    ));
    let super::NeutralConfigKind::Select {
        current_value,
        choices,
    } = &thinking.kind
    else {
        panic!("thought_level must be select");
    };
    assert_eq!(current_value, "medium");
    assert_eq!(
        choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(),
        vec!["off", "low", "medium", "high"]
    );
    assert_eq!(
        choices.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["off", "low", "medium", "high"]
    );

    for value in ["fake-provider/does-not-exist", "noslash"] {
        let c = spawn();
        let err = c.set_model(value).expect_err("set_model must fail");
        match value {
            "fake-provider/does-not-exist" => {
                assert!(err.contains("Model not found"), "unexpected error: {err}");
            }
            "noslash" => assert_eq!(err, "model must be provider/id"),
            _ => unreachable!(),
        }
        assert_eq!(c.applied_model(), "fake-provider/fake-model");
        assert_eq!(model_value(&c), "fake-provider/fake-model");
    }

    client
        .set_model("fake-provider/fake-nonreasoning")
        .expect("set_model");
    assert_eq!(client.applied_model(), "fake-provider/fake-nonreasoning");
    assert_eq!(model_value(&client), "fake-provider/fake-nonreasoning");

    client.set_thinking_level("high").expect("thinking");
    let super::NeutralConfigKind::Select { current_value, .. } = &client
        .config_options()
        .into_iter()
        .find(|o| o.id == "thought_level")
        .expect("thought")
        .kind
    else {
        panic!("select");
    };
    assert_eq!(current_value, "high");

    client.core().shutdown();
    assert!(client.set_model("fake-provider/fake-model").is_err());
    assert!(client.set_thinking_level("high").is_err());

    let shared = spawn_with(&["--shared-model-ids"]);
    assert_eq!(shared.applied_model(), "other-provider/fake-model");
    assert_eq!(model_value(&shared), "other-provider/fake-model");
    let super::NeutralConfigKind::Select { choices, .. } = &shared
        .config_options()
        .into_iter()
        .find(|o| o.id == "model")
        .expect("model")
        .kind
    else {
        panic!("select");
    };
    let v: Vec<_> = choices.iter().map(|c| c.value.as_str()).collect();
    assert!(v.contains(&"fake-provider/fake-model") && v.contains(&"other-provider/fake-model"));
}
