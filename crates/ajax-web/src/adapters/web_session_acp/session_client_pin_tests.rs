use std::path::Path;

use super::session_client::{with_test_pi_program, SessionClient};
use super::{
    LaunchPolicy, NeutralConfigKind, NeutralConfigOption, SessionConfigValue, SessionSpawnReport,
};
use ajax_core::models::AgentClient;

fn m() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn spawn(pin: &str) -> (SessionClient, SessionSpawnReport) {
    SessionClient::spawn_with_operator_pin(AgentClient::Pi, m(), pin, None, LaunchPolicy::default())
        .expect("fake pi rpc spawn must succeed")
}

fn thought(options: Option<&Vec<NeutralConfigOption>>) -> Option<String> {
    options?
        .iter()
        .find(|o| o.id == "thought_level")
        .map(|o| match &o.kind {
            NeutralConfigKind::Select { current_value, .. } => current_value.clone(),
            _ => "not-a-select".to_string(),
        })
}

fn expect_model_err(r: &SessionSpawnReport) {
    let err = r
        .model_apply_error
        .as_deref()
        .expect("the model failure must be reported");
    assert!(
        err.contains("Model not found"),
        "expected a Pi model error, got {err}"
    );
}

#[test]
fn spawn_with_operator_pin_and_apply_config_option_variants() {
    with_test_pi_program(&m().join("tests/fixtures/fake_pi_rpc.js"), &[], || {
        let (mut c, r) = spawn("fake-provider/fake-model|thought_level=high");
        assert!(r.model_apply_error.is_none());
        assert_eq!(r.applied_model, "fake-provider/fake-model");
        assert_eq!(thought(r.config_options.as_ref()), Some("high".to_string()));
        c.shutdown();

        let (mut c, r) = spawn("fake-provider/does-not-exist");
        expect_model_err(&r);
        assert_eq!(
            r.applied_model, "fake-provider/fake-model",
            "the applied model must stay unchanged after a failed pin"
        );
        c.shutdown();

        let (mut c, r) = spawn("fake-provider/does-not-exist|thought_level=low");
        expect_model_err(&r);
        assert_eq!(
            thought(r.config_options.as_ref()),
            Some("low".to_string()),
            "the later thought_level step must still apply"
        );
        c.shutdown();

        for pin in ["default", ""] {
            let (mut c, r) = spawn(pin);
            assert!(
                r.model_apply_error.is_none(),
                "unspecified pin {pin:?} must not error"
            );
            assert_eq!(r.applied_model, "fake-provider/fake-model");
            assert_eq!(
                thought(r.config_options.as_ref()),
                Some("medium".to_string()),
                "unspecified pin {pin:?} must leave thinking untouched"
            );
            c.shutdown();
        }

        let (mut c, r) = spawn("fake-provider/fake-model|vocabulary=large");
        assert!(r.model_apply_error.is_none());
        assert_eq!(
            thought(r.config_options.as_ref()),
            Some("medium".to_string()),
            "unknown option ids must be ignored without error"
        );
        c.shutdown();

        let (mut c, _) = spawn("");
        let o = c
            .apply_config_option(
                "thought_level",
                SessionConfigValue::Select("low".to_string()),
            )
            .expect("apply_config_option should report rather than fail");
        assert!(o.error.is_none());
        assert_eq!(thought(o.config_options.as_ref()), Some("low".to_string()));
        let o = c
            .apply_config_option("nope", SessionConfigValue::Select("x".to_string()))
            .expect("apply_config_option should report rather than fail");
        let err = o
            .error
            .as_deref()
            .expect("unknown option ids must be reported");
        assert!(err.contains("unsupported Pi option nope"), "{err}");
        let o = c
            .apply_config_option("model", SessionConfigValue::Boolean(true))
            .expect("apply_config_option should report rather than fail");
        assert!(
            o.error.is_some(),
            "a Boolean model value must be reported as unsupported"
        );
        c.shutdown();
    });
}
