use std::path::Path;
use std::time::Duration;

use super::claude_sdk_client::ClaudeSdkClient;

const TIMEOUT: Duration = Duration::from_secs(10);

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn spawn_client() -> ClaudeSdkClient {
    let dir = manifest_dir();
    let args = vec![
        dir.join("sidecar/claude_sdk_sidecar.mjs")
            .to_string_lossy()
            .into_owned(),
        "--sdk-module".to_string(),
        dir.join("tests/fixtures/fake_claude_sdk.mjs")
            .to_string_lossy()
            .into_owned(),
    ];
    ClaudeSdkClient::spawn(
        Path::new("node"),
        &args,
        manifest_dir(),
        None,
        None,
        TIMEOUT,
    )
    .expect("claude sdk sidecar must spawn against the fake fixture (is node installed?)")
}

fn model_select(
    options: &[super::NeutralConfigOption],
) -> (String, Vec<super::NeutralConfigChoice>) {
    let option = options
        .iter()
        .find(|option| option.id == "model")
        .expect("the fake SDK advertises a model config option");
    match &option.kind {
        super::NeutralConfigKind::Select {
            current_value,
            choices,
            ..
        } => (current_value.clone(), choices.clone()),
        other => panic!("model option should be a select, got {other:?}"),
    }
}

#[test]
fn set_model_validates_against_advertised_values() {
    let client = spawn_client();
    let (before_option, _) = model_select(&client.config_options());
    let before_applied = client.applied_model();
    assert_eq!(before_applied, "default");

    let err = client
        .set_model("not-a-model")
        .expect_err("unknown model values must be rejected locally");
    assert!(
        err.contains("unknown model"),
        "expected an 'unknown model' error, got: {err}"
    );
    assert_eq!(client.applied_model(), before_applied);
    assert_eq!(model_select(&client.config_options()).0, before_option);

    let entries: Vec<String> = model_select(&client.config_options())
        .1
        .iter()
        .map(|entry| entry.value.clone())
        .collect();
    assert!(
        entries.contains(&"haiku".to_string()),
        "fake SDK must advertise 'haiku': {entries:?}"
    );

    client
        .set_model("haiku")
        .expect("an advertised model value must pass validation and the round trip");
    assert_eq!(client.applied_model(), "haiku");

    client
        .set_model("default")
        .expect("the fake SDK's default model value must pass validation");
    assert_eq!(client.applied_model(), "default");
}

const SIDECAR_SOURCE: &str = include_str!("../../../sidecar/claude_sdk_sidecar.mjs");

#[test]
fn sidecar_has_no_environment_sdk_module_route() {
    let marker = concat!("AJAX_", "CLAUDE_", "SDK_", "MODULE");
    assert!(
        !SIDECAR_SOURCE.contains(marker),
        "the sidecar must not load the SDK module from an environment variable; \
         only the --sdk-module argv route (plus package/npm locations) is allowed"
    );
}
