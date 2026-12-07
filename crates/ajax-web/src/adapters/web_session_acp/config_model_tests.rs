use super::config_model::{NeutralConfigCategory, NeutralConfigKind, NeutralConfigOption};
use agent_client_protocol::v1::schema::{
    SessionConfigBoolean, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelect, SessionConfigSelectGroup, SessionConfigSelectOption,
    SessionConfigSelectOptions,
};

fn choice(value: &str, name: &str, description: Option<&str>) -> SessionConfigSelectOption {
    let mut option = SessionConfigSelectOption::new(value.to_string(), name.to_string());
    if let Some(description) = description {
        option.description = Some(description.to_string());
    }
    option
}

fn select_option(
    id: &str,
    current: &str,
    options: Vec<SessionConfigSelectOption>,
) -> SessionConfigOption {
    SessionConfigOption::new(
        id.to_string(),
        format!("name-{id}"),
        SessionConfigKind::Select(SessionConfigSelect::new(current.to_string(), options)),
    )
}

#[test]
fn select_option_round_trips_to_neutral_and_back() {
    let acp = select_option(
        "model",
        "opus",
        vec![
            choice("opus", "Claude Opus 4.8", Some("Fast and intelligent.")),
            choice("sonnet", "Claude Sonnet 4.5", None),
            choice("haiku", "Claude Haiku 4.5", Some("Quick drafts.")),
        ],
    );
    let neutral: NeutralConfigOption = (&acp).into();
    assert_eq!(neutral.id, "model");
    match &neutral.kind {
        NeutralConfigKind::Select {
            current_value,
            choices,
        } => {
            assert_eq!(current_value, "opus");
            assert_eq!(choices.len(), 3);
            assert_eq!(choices[0].value, "opus");
            assert_eq!(
                choices[0].description.as_deref(),
                Some("Fast and intelligent.")
            );
            assert_eq!(choices[1].description, None);
        }
        other => panic!("expected select kind, got {other:?}"),
    }
    assert_eq!(SessionConfigOption::from(&neutral), acp);
}

#[test]
fn select_with_description_and_category_round_trips() {
    let acp = select_option(
        "model",
        "opus",
        vec![
            choice("opus", "Claude Opus 4.8", Some("Fast and intelligent.")),
            choice("sonnet", "Claude Sonnet 4.5", None),
            choice("haiku", "Claude Haiku 4.5", Some("Quick drafts.")),
        ],
    );
    let with_meta = SessionConfigOption::new(
        "model".to_string(),
        "Model".to_string(),
        match acp.kind {
            SessionConfigKind::Select(select) => SessionConfigKind::Select(select),
            other => panic!("expected select kind, got {other:?}"),
        },
    )
    .description(Some("Pick a model".to_string()))
    .category(SessionConfigOptionCategory::Model);
    let neutral = NeutralConfigOption::from(&with_meta);
    assert_eq!(neutral.name, "Model");
    assert_eq!(neutral.description.as_deref(), Some("Pick a model"));
    assert_eq!(neutral.category, Some(NeutralConfigCategory::Model));
    assert_eq!(SessionConfigOption::from(&neutral), with_meta);
}

#[test]
fn select_without_category_round_trips_through_neutral_options() {
    for acp in [
        select_option(
            "thought_level",
            "high",
            vec![choice("low", "Low", None), choice("high", "High", None)],
        ),
        select_option(
            "mode",
            "code",
            vec![
                choice("chat", "Chat", None),
                choice("code", "Code", Some("Writes code.")),
            ],
        ),
        select_option("model", "sonnet", vec![choice("sonnet", "Sonnet", None)]),
    ] {
        let neutral: NeutralConfigOption = (&acp).into();
        if acp.id.0.as_ref() == "thought_level" || acp.id.0.as_ref() == "mode" {
            assert_eq!(neutral.category, None);
            assert_eq!(neutral.description, None);
        }
        assert_eq!(SessionConfigOption::from(&neutral), acp);
        let round = super::config_model::neutral_options(std::slice::from_ref(&acp));
        assert_eq!(super::config_model::acp_options(&round), vec![acp]);
    }
}

#[test]
fn grouped_select_flattens_to_ungrouped_on_round_trip() {
    let groups = vec![
        SessionConfigSelectGroup::new(
            "anthropic".to_string(),
            "Anthropic".to_string(),
            vec![
                choice("opus", "Claude Opus 4.8", None),
                choice("haiku", "Claude Haiku 4.5", None),
            ],
        ),
        SessionConfigSelectGroup::new(
            "openai".to_string(),
            "OpenAI".to_string(),
            vec![choice("gpt", "GPT-5.6", None)],
        ),
    ];
    let grouped = SessionConfigOption::new(
        "model".to_string(),
        "Model".to_string(),
        SessionConfigKind::Select(SessionConfigSelect::new(
            "opus".to_string(),
            SessionConfigSelectOptions::Grouped(groups),
        )),
    );
    let grouped_neutral = NeutralConfigOption::from(&grouped);
    match &grouped_neutral.kind {
        NeutralConfigKind::Select { choices, .. } => assert_eq!(
            choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(),
            vec!["opus", "haiku", "gpt"]
        ),
        other => panic!("expected select kind, got {other:?}"),
    }
    let flattened = SessionConfigOption::from(&NeutralConfigOption::from(&grouped));
    assert_eq!(
        flattened,
        SessionConfigOption::new(
            "model".to_string(),
            "Model".to_string(),
            SessionConfigKind::Select(SessionConfigSelect::new(
                "opus".to_string(),
                vec![
                    choice("opus", "Claude Opus 4.8", None),
                    choice("haiku", "Claude Haiku 4.5", None),
                    choice("gpt", "GPT-5.6", None),
                ],
            )),
        )
    );
}

#[test]
fn boolean_config_round_trips_with_model_config_category() {
    let boolean_acp = SessionConfigOption::new(
        "fast".to_string(),
        "Fast mode".to_string(),
        SessionConfigKind::Boolean(SessionConfigBoolean::new(true)),
    )
    .category(SessionConfigOptionCategory::ModelConfig);
    let boolean_neutral = NeutralConfigOption::from(&boolean_acp);
    match &boolean_neutral.kind {
        NeutralConfigKind::Boolean { current_value } => assert!(current_value),
        other => panic!("expected boolean kind, got {other:?}"),
    }
    assert_eq!(
        SessionConfigOption::from(&NeutralConfigOption {
            id: "fast".to_string(),
            name: "Fast mode".to_string(),
            description: None,
            category: Some(NeutralConfigCategory::Other("model_config".to_string())),
            kind: NeutralConfigKind::Boolean {
                current_value: false,
            },
        }),
        SessionConfigOption::new(
            "fast".to_string(),
            "Fast mode".to_string(),
            SessionConfigKind::Boolean(SessionConfigBoolean::new(false)),
        )
        .category(SessionConfigOptionCategory::ModelConfig)
    );
}

#[test]
fn config_category_round_trips_between_acp_and_neutral() {
    for (acp_category, neutral_expected) in [
        (
            SessionConfigOptionCategory::Mode,
            NeutralConfigCategory::Other("mode".to_string()),
        ),
        (
            SessionConfigOptionCategory::Model,
            NeutralConfigCategory::Model,
        ),
        (
            SessionConfigOptionCategory::ModelConfig,
            NeutralConfigCategory::Other("model_config".to_string()),
        ),
        (
            SessionConfigOptionCategory::ThoughtLevel,
            NeutralConfigCategory::ThoughtLevel,
        ),
        (
            SessionConfigOptionCategory::Other("_custom".to_string()),
            NeutralConfigCategory::Other("_custom".to_string()),
        ),
    ] {
        let neutral: NeutralConfigCategory = (&acp_category).into();
        assert_eq!(neutral, neutral_expected);
        assert_eq!(SessionConfigOptionCategory::from(&neutral), acp_category);
    }
}

#[test]
fn unsupported_kind_maps_to_empty_select_placeholder() {
    let unsupported = NeutralConfigOption {
        id: "future".to_string(),
        name: "Future kind".to_string(),
        description: Some("Unknown payload".to_string()),
        category: Some(NeutralConfigCategory::Other("_custom".to_string())),
        kind: NeutralConfigKind::Unsupported,
    };
    let placeholder = SessionConfigOption::from(&unsupported);
    assert_eq!(&*placeholder.id.0, "future");
    assert_eq!(placeholder.name, "Future kind");
    assert_eq!(placeholder.description.as_deref(), Some("Unknown payload"));
    assert_eq!(
        placeholder.category,
        Some(SessionConfigOptionCategory::Other("_custom".to_string()))
    );
    assert_eq!(
        placeholder.kind,
        SessionConfigKind::Select(SessionConfigSelect::new(
            String::new(),
            SessionConfigSelectOptions::Ungrouped(Vec::new()),
        ))
    );
    match NeutralConfigOption::from(&placeholder).kind {
        NeutralConfigKind::Select {
            current_value,
            choices,
        } => {
            assert_eq!(current_value, "");
            assert!(choices.is_empty());
        }
        other => panic!("expected empty select kind, got {other:?}"),
    }
}

#[test]
fn descriptor_and_persist_helpers_match_acp_counterparts() {
    let acp = vec![
        select_option(
            "model",
            "opus",
            vec![
                choice("opus", "Claude Opus 4.8", Some("Fast and intelligent.")),
                choice("sonnet", "Claude Sonnet 4.5", None),
            ],
        )
        .category(SessionConfigOptionCategory::Model),
        select_option(
            "thought_level",
            "high",
            vec![choice("low", "Low", None), choice("high", "High", None)],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::new(
            "fast".to_string(),
            "Fast mode".to_string(),
            SessionConfigKind::Boolean(SessionConfigBoolean::new(true)),
        )
        .category(SessionConfigOptionCategory::ModelConfig),
    ];
    let neutral = super::config_model::neutral_options(&acp);
    assert_eq!(super::config_model::descriptors_from_neutral(&neutral), {
        super::config_option_descriptors::config_option_descriptors(&acp)
    });
    assert_eq!(
        super::config_model::persisted_model_id(&neutral),
        super::config_options::applied_model_id_for_persist(&acp)
    );
    assert_eq!(
        super::config_model::triggers_model_persist(&neutral, "model"),
        super::config_options::option_triggers_model_persist(&acp, "model")
    );

    let model = select_option("model", "opus", vec![choice("opus", "Opus", None)])
        .category(SessionConfigOptionCategory::Model);
    let mut neutral_only = super::config_model::neutral_options(&[model]);
    neutral_only.insert(
        0,
        NeutralConfigOption {
            id: "future".to_string(),
            name: "Future kind".to_string(),
            description: None,
            category: Some(NeutralConfigCategory::Other("_custom".to_string())),
            kind: NeutralConfigKind::Unsupported,
        },
    );
    let descriptors = super::config_model::descriptors_from_neutral(&neutral_only);
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id, "model");
}
