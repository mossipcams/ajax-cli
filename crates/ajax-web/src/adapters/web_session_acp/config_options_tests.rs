use super::config_option_descriptors::config_option_descriptors;
use super::config_options::*;
use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigOptionValue,
    SessionConfigSelectOption, SessionConfigSelectOptions, SessionConfigValueId,
};
use serde_json::json;

fn opt(value: &str, label: &str) -> SessionConfigSelectOption {
    SessionConfigSelectOption::new(value.to_string(), label.to_string())
}

fn model_select(current: &str, choices: &[(&str, &str)]) -> SessionConfigOption {
    SessionConfigOption::select(
        "model",
        "Model",
        current.to_string(),
        choices
            .iter()
            .map(|(value, label)| opt(value, label))
            .collect::<Vec<_>>(),
    )
    .category(SessionConfigOptionCategory::Model)
}

fn parameterized_options() -> Vec<SessionConfigOption> {
    vec![
        model_select(
            "composer-2.5",
            &[("composer-2.5", "Composer"), ("grok-4.6", "Grok 4.6")],
        ),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "high",
            vec![opt("high", "High"), opt("medium", "Medium")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", true)
            .category(SessionConfigOptionCategory::ModelConfig),
    ]
}

fn model_step_is(steps: &[ConfigApplyStep], value: &str) -> bool {
    let want = SessionConfigOptionValue::value_id(value.to_string());
    steps
        .iter()
        .any(|step| step.config_id == "model" && step.value == want)
}

fn set_select_current(option: &mut SessionConfigOption, value: &str) {
    if let SessionConfigKind::Select(select) = &mut option.kind {
        select.current_value = SessionConfigValueId::from(value.to_string());
    }
}

fn set_bool_current(option: &mut SessionConfigOption, value: bool) {
    if let SessionConfigKind::Boolean(boolean) = &mut option.kind {
        boolean.current_value = value;
    }
}

fn thinking_pin() -> &'static str {
    "claude-opus-5-thinking|effort=high|fast=false"
}

fn split_catalog_high_pin_options() -> Vec<SessionConfigOption> {
    vec![
        model_select(
            "composer-2.5",
            &[
                ("composer-2.5", "Composer"),
                ("grok-4.6", "Grok 4.6"),
                ("gpt-5.6-sol", "GPT 5.6 Sol"),
                ("claude-opus-5", "Claude Opus 5"),
            ],
        ),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "high",
            vec![opt("high", "High"), opt("medium", "Medium")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", true)
            .category(SessionConfigOptionCategory::ModelConfig),
    ]
}

#[test]
fn config_option_read_validate_persist_descriptors_issue_1014() {
    let options = parameterized_options();
    assert_eq!(
        read_model_applied(Some(&options)).as_deref(),
        Some("composer-2.5")
    );
    for id in ["model", "fast", "effort"] {
        assert!(option_triggers_model_persist(&options, id));
    }
    assert_eq!(
        wire_value_to_session_value(SessionConfigValue::Select("composer-2.5".to_string())),
        SessionConfigOptionValue::value_id("composer-2.5")
    );
    assert_eq!(
        wire_value_to_session_value(SessionConfigValue::Boolean(true)),
        SessionConfigOptionValue::boolean(true)
    );
    assert!(
        validate_config_change(&options, "model", &SessionConfigOptionValue::boolean(true))
            .is_err()
    );
    assert!(validate_config_change(
        &options,
        "fast",
        &SessionConfigOptionValue::value_id("true")
    )
    .is_err());
    assert!(validate_config_change(
        &options,
        "model",
        &SessionConfigOptionValue::value_id("not-advertised")
    )
    .is_err());
    assert!(validate_config_change(
        &options,
        "model",
        &SessionConfigOptionValue::value_id("grok-4.6")
    )
    .is_ok());
    assert_eq!(
        applied_model_id_for_persist(&options).as_deref(),
        Ok("composer-2.5|effort=high|fast=true")
    );

    let mut grok = vec![
        model_select(
            "grok-4.6",
            &[("grok-4.6", "Grok 4.6"), ("composer-2.5", "Composer")],
        ),
        SessionConfigOption::select(
            "reasoning",
            "Effort",
            "high",
            vec![opt("high", "High"), opt("low", "Low")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", false)
            .category(SessionConfigOptionCategory::ModelConfig),
    ];
    set_select_current(&mut grok[0], "grok-4.6");
    assert_eq!(
        applied_model_id_for_persist(&grok).as_deref(),
        Ok("grok-4.6|reasoning=high|fast=false")
    );
    set_select_current(&mut grok[0], "default[]");
    assert_eq!(applied_model_id_for_persist(&grok).as_deref(), Ok("auto"));

    let descriptors = config_option_descriptors(&options);
    let fast_desc = descriptors
        .iter()
        .find(|descriptor| descriptor.id == "fast")
        .expect("fast descriptor");
    assert_eq!(fast_desc.kind, "boolean");
    assert_eq!(fast_desc.current_value, json!(true));

    let fast_select = vec![
        model_select("composer-2.5", &[("composer-2.5", "Composer 2.5")]),
        SessionConfigOption::select(
            "fast",
            "Fast",
            "false",
            vec![opt("false", "Off"), opt("true", "Fast")],
        )
        .category(SessionConfigOptionCategory::ModelConfig),
    ];
    let fast = model_config_boolean_option(&fast_select).expect("fast option");
    assert_eq!(read_fast_current_value(fast), Some(false));
    assert!(option_triggers_model_persist(&fast_select, "fast"));
    assert_eq!(
        applied_model_id_for_persist(&fast_select).as_deref(),
        Ok("composer-2.5|fast=false")
    );
}

#[test]
fn map_pin_rejects_catalog_id_as_config_value_issue_954() {
    assert!(map_pin_to_apply_steps(
        &[model_select(
            "harness-default",
            &[("harness-default", "Default")]
        )],
        "cursor-grok-4.6-high",
        true
    )
    .is_err());
}

#[test]
fn find_option_by_category_prefers_effort_over_reasoning_issue_1010() {
    for options in [
        vec![
            SessionConfigOption::select(
                "reasoning",
                "Reasoning",
                "high",
                vec![opt("high", "High")],
            )
            .category(SessionConfigOptionCategory::ThoughtLevel),
            SessionConfigOption::select("effort", "Effort", "high", vec![opt("high", "High")])
                .category(SessionConfigOptionCategory::ThoughtLevel),
        ],
        vec![
            SessionConfigOption::select("mode", "Mode", "default", vec![opt("default", "Default")])
                .category(SessionConfigOptionCategory::Mode),
            SessionConfigOption::select("effort", "Thinking", "high", vec![opt("high", "High")])
                .category(SessionConfigOptionCategory::ThoughtLevel),
        ],
    ] {
        assert_eq!(
            thought_level_option(&options).map(|option| option.id.0.as_ref()),
            Some("effort")
        );
    }
}

#[test]
fn catalog_grok_high_pin_maps_model_effort_and_fast_steps_issue_997() {
    let options = parameterized_options();
    let steps = map_pin_to_apply_steps(&options, "cursor-grok-4.6-high", true).expect("mapped");
    assert!(steps.iter().any(|step| {
        step.config_id == "model"
            && step.value
                == SessionConfigOptionValue::value_id(SessionConfigValueId::from("grok-4.6"))
    }));
    assert!(steps.iter().any(|step| {
        step.config_id == "effort" && step.value == SessionConfigOptionValue::value_id("high")
    }));
    assert!(steps.iter().any(|step| {
        step.config_id == "fast" && step.value == SessionConfigOptionValue::boolean(false)
    }));
}

#[test]
fn wire_pin_format_maps_fast_boolean_issue_997() {
    let options = parameterized_options();
    let wire =
        map_pin_to_apply_steps(&options, "grok-4.6|effort=high|fast=false", true).expect("mapped");
    assert_eq!(
        wire.iter()
            .find(|step| step.config_id == "fast")
            .expect("fast step")
            .value,
        SessionConfigOptionValue::boolean(false)
    );
}

#[test]
fn pin_satisfied_tracks_grok_high_and_rejects_embedded_catalog_id_issue_997() {
    let mut satisfied = parameterized_options();
    set_select_current(&mut satisfied[0], "grok-4.6");
    set_select_current(&mut satisfied[1], "high");
    set_bool_current(&mut satisfied[2], false);
    assert!(pin_satisfied(
        Some(&satisfied),
        "cursor-grok-4.6-high",
        true
    ));
    set_bool_current(&mut satisfied[2], true);
    assert!(!pin_satisfied(
        Some(&satisfied),
        "cursor-grok-4.6-high",
        true
    ));

    assert!(!pin_satisfied(
        Some(&[model_select(
            "cursor-grok-4.6-high",
            &[
                ("composer-2.5[fast=true]", "Composer Fast"),
                ("grok-4.6[effort=high,fast=true]", "Grok High Fast"),
            ],
        )]),
        "cursor-grok-4.6-high",
        true
    ));
}

#[test]
fn pipe_pin_maps_reasoning_and_fast_steps_issue_997() {
    let pipe_steps = map_pin_to_apply_steps(
        &[
            model_select(
                "grok-4.6",
                &[("grok-4.6", "Grok 4.6"), ("composer-2.5", "Composer")],
            ),
            SessionConfigOption::select(
                "reasoning",
                "Effort",
                "high",
                vec![opt("high", "High"), opt("low", "Low")],
            )
            .category(SessionConfigOptionCategory::ThoughtLevel),
            SessionConfigOption::boolean("fast", "Fast", false)
                .category(SessionConfigOptionCategory::ModelConfig),
        ],
        "grok-4.6|reasoning=high|fast=false",
        true,
    )
    .expect("mapped");
    assert!(pipe_steps.iter().any(|step| {
        step.config_id == "reasoning" && step.value == SessionConfigOptionValue::value_id("high")
    }));
    assert!(pipe_steps.iter().any(|step| {
        step.config_id == "fast" && step.value == SessionConfigOptionValue::boolean(false)
    }));
}

#[test]
fn catalog_grok_high_pin_errors_without_thought_level_option_issue_997() {
    assert!(map_pin_to_apply_steps(
        &[
            model_select(
                "composer-2.5",
                &[("composer-2.5", "Composer"), ("grok-4.6", "Grok 4.6")],
            ),
            SessionConfigOption::boolean("fast", "Fast", true)
                .category(SessionConfigOptionCategory::ModelConfig),
        ],
        "cursor-grok-4.6-high",
        true
    )
    .is_err());
}

#[test]
fn split_catalog_high_pins_apply_steps_after_model_reset_issue_997() {
    for (catalog_pin, model_value) in [
        ("cursor-grok-4.6-high", "grok-4.6"),
        ("gpt-5.6-sol-high", "gpt-5.6-sol"),
        ("claude-opus-5-high", "claude-opus-5"),
    ] {
        let split_catalog = split_catalog_high_pin_options();
        let target_steps =
            map_pin_to_apply_steps(&split_catalog, catalog_pin, true).expect("mapped");
        let mut state = split_catalog;
        set_select_current(&mut state[0], "composer-2.5");
        set_select_current(&mut state[1], "high");
        set_bool_current(&mut state[2], false);
        let first_pending = apply_steps_needing_send(&state, &target_steps);
        assert_eq!(first_pending.len(), 1, "{catalog_pin}: only model pending");
        assert_eq!(first_pending[0].config_id, "model");
        set_select_current(&mut state[0], model_value);
        set_select_current(&mut state[1], "medium");
        set_bool_current(&mut state[2], true);
        let second_pending = apply_steps_needing_send(&state, &target_steps);
        assert!(
            second_pending.iter().any(|step| step.config_id == "effort"),
            "{catalog_pin}: effort must be re-sent after model set_config reset"
        );
        assert!(
            second_pending.iter().any(|step| step.config_id == "fast"),
            "{catalog_pin}: fast must be re-sent after model set_config reset"
        );
        assert!(
            !pin_satisfied(Some(&state), catalog_pin, true),
            "{catalog_pin}: pin must stay unsatisfied until siblings match"
        );
        set_select_current(&mut state[1], "high");
        set_bool_current(&mut state[2], false);
        assert!(
            apply_steps_needing_send(&state, &target_steps).is_empty(),
            "{catalog_pin}: no steps left once siblings match"
        );
        assert!(
            pin_satisfied(Some(&state), catalog_pin, true),
            "{catalog_pin}: pin satisfied when all mapped options match"
        );
    }
}

#[test]
fn thinking_bracket_medium_pin_maps_single_model_step_issue_1013() {
    let bracket = vec![model_select(
        "grok-4.6",
        &[
            ("composer-2.5", "Composer"),
            ("grok-4.6", "Grok 4.6"),
            (
                "claude-opus-5[thinking=true,effort=medium,fast=false]",
                "Claude Opus 5 Thinking Medium",
            ),
            (
                "claude-opus-5[thinking=true,effort=high,fast=false]",
                "Claude Opus 5 Thinking High",
            ),
        ],
    )];
    let medium =
        map_pin_to_apply_steps(&bracket, "claude-opus-5-thinking-medium", true).expect("mapped");
    assert!(model_step_is(
        &medium,
        "claude-opus-5[thinking=true,effort=medium,fast=false]"
    ));
    assert_eq!(medium.len(), 1);
}

#[test]
fn grok_only_low_pins_satisfy_without_steps_issue_1013() {
    let grok_only = vec![
        model_select(
            "grok-4.6",
            &[
                ("composer-2.5", "Composer"),
                ("grok-4.6", "Grok 4.6"),
                ("grok-4.6[effort=high,fast=false]", "Grok 4.6 High"),
                ("grok-4.6[effort=high,fast=true]", "Grok 4.6 High Fast"),
            ],
        ),
        SessionConfigOption::boolean("fast", "Fast", false)
            .category(SessionConfigOptionCategory::ModelConfig),
    ];
    assert!(
        map_pin_to_apply_steps(&grok_only, "cursor-grok-4.6-low", true)
            .expect("mapped")
            .is_empty()
    );
    assert!(pin_satisfied(Some(&grok_only), "cursor-grok-4.6-low", true));
    assert!(
        map_pin_to_apply_steps(&grok_only, "cursor-grok-4.6-low-fast", true)
            .expect("mapped")
            .iter()
            .any(|step| {
                step.config_id == "fast" && step.value == SessionConfigOptionValue::boolean(true)
            })
    );
    let mut applied = grok_only.clone();
    set_bool_current(&mut applied[1], true);
    assert!(pin_satisfied(
        Some(&applied),
        "cursor-grok-4.6-low-fast",
        true
    ));
}

#[test]
fn thinking_bracket_applied_persist_id_and_pin_satisfied_issue_1013() {
    let bracket = vec![model_select(
        "grok-4.6",
        &[
            ("composer-2.5", "Composer"),
            ("grok-4.6", "Grok 4.6"),
            (
                "claude-opus-5[thinking=true,effort=medium,fast=false]",
                "Claude Opus 5 Thinking Medium",
            ),
            (
                "claude-opus-5[thinking=true,effort=high,fast=false]",
                "Claude Opus 5 Thinking High",
            ),
        ],
    )];
    let mut bracket_applied = bracket.clone();
    set_select_current(
        &mut bracket_applied[0],
        "claude-opus-5[thinking=true,effort=medium,fast=false]",
    );
    assert_eq!(
        applied_model_id_for_persist(&bracket_applied).as_deref(),
        Ok("claude-opus-5-thinking|effort=medium|fast=false")
    );
    assert!(pin_satisfied(
        Some(&bracket_applied),
        "claude-opus-5-thinking-medium",
        true
    ));
}

#[test]
fn split_thinking_pin_maps_model_effort_and_fast_issue_1013() {
    let split = vec![
        model_select(
            "composer-2.5",
            &[
                ("composer-2.5", "Composer"),
                ("claude-opus-5-thinking", "Claude Opus 5 Thinking"),
            ],
        ),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "medium",
            vec![opt("high", "High"), opt("medium", "Medium")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", true)
            .category(SessionConfigOptionCategory::ModelConfig),
    ];
    let split_steps = map_pin_to_apply_steps(&split, thinking_pin(), true).expect("mapped");
    assert!(model_step_is(&split_steps, "claude-opus-5-thinking"));
    assert!(split_steps.iter().any(|step| {
        step.config_id == "effort" && step.value == SessionConfigOptionValue::value_id("high")
    }));
    assert!(split_steps.iter().any(|step| {
        step.config_id == "fast" && step.value == SessionConfigOptionValue::boolean(false)
    }));
}

#[test]
fn exploded_thinking_pin_maps_single_high_variant_issue_1013() {
    let exploded = vec![model_select(
        "composer-2.5",
        &[
            ("composer-2.5", "Composer"),
            ("claude-opus-5-thinking-high", "Claude Opus 5 Thinking High"),
            (
                "claude-opus-5-thinking-high-fast",
                "Claude Opus 5 Thinking High Fast",
            ),
            ("claude-opus-5-high", "Claude Opus 5 High"),
        ],
    )];
    let exploded_steps = map_pin_to_apply_steps(&exploded, thinking_pin(), true).expect("mapped");
    assert!(model_step_is(
        &exploded_steps,
        "claude-opus-5-thinking-high"
    ));
    assert_eq!(exploded_steps.len(), 1);
}

#[test]
fn split_catalog_prefers_bracket_value_over_exploded_high_issue_1013() {
    let split = vec![
        model_select(
            "composer-2.5",
            &[
                ("composer-2.5", "Composer"),
                ("claude-opus-5-thinking", "Claude Opus 5 Thinking"),
            ],
        ),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "medium",
            vec![opt("high", "High"), opt("medium", "Medium")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", true)
            .category(SessionConfigOptionCategory::ModelConfig),
    ];
    let mut both = split.clone();
    if let SessionConfigKind::Select(select) = &mut both[0].kind {
        select.options = SessionConfigSelectOptions::Ungrouped(vec![
            opt("composer-2.5", "Composer"),
            opt("claude-opus-5-thinking", "Claude Opus 5 Thinking"),
            opt("claude-opus-5-thinking-high", "Claude Opus 5 Thinking High"),
        ]);
    }
    let both_steps = map_pin_to_apply_steps(&both, thinking_pin(), true).expect("mapped");
    assert!(model_step_is(&both_steps, "claude-opus-5-thinking"));
    assert!(!model_step_is(&both_steps, "claude-opus-5-thinking-high"));
    assert!(both_steps.iter().any(|step| step.config_id == "effort"));
}

#[test]
fn missing_exploded_and_split_thinking_variants_return_error_issue_1013() {
    let exploded = vec![model_select(
        "composer-2.5",
        &[
            ("composer-2.5", "Composer"),
            ("claude-opus-5-thinking-high", "Claude Opus 5 Thinking High"),
            (
                "claude-opus-5-thinking-high-fast",
                "Claude Opus 5 Thinking High Fast",
            ),
            ("claude-opus-5-high", "Claude Opus 5 High"),
        ],
    )];
    let split = vec![
        model_select(
            "composer-2.5",
            &[
                ("composer-2.5", "Composer"),
                ("claude-opus-5-thinking", "Claude Opus 5 Thinking"),
            ],
        ),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "medium",
            vec![opt("high", "High"), opt("medium", "Medium")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
        SessionConfigOption::boolean("fast", "Fast", true)
            .category(SessionConfigOptionCategory::ModelConfig),
    ];
    let mut missing_exploded = exploded.clone();
    if let SessionConfigKind::Select(select) = &mut missing_exploded[0].kind {
        select.options = SessionConfigSelectOptions::Ungrouped(vec![
            opt("composer-2.5", "Composer"),
            opt(
                "claude-opus-5-thinking-medium",
                "Claude Opus 5 Thinking Medium",
            ),
        ]);
    }
    assert!(map_pin_to_apply_steps(&missing_exploded, thinking_pin(), true).is_err());

    let mut missing_split = split.clone();
    if let SessionConfigKind::Select(select) = &mut missing_split[1].kind {
        select.options = SessionConfigSelectOptions::Ungrouped(vec![opt("medium", "Medium")]);
    }
    assert!(map_pin_to_apply_steps(&missing_split, thinking_pin(), true).is_err());
}

#[test]
fn exploded_thinking_pins_map_wire_and_catalog_ids_issue_1013() {
    let exploded = vec![model_select(
        "composer-2.5",
        &[
            ("composer-2.5", "Composer"),
            ("claude-opus-5-thinking-high", "Claude Opus 5 Thinking High"),
            (
                "claude-opus-5-thinking-high-fast",
                "Claude Opus 5 Thinking High Fast",
            ),
            ("claude-opus-5-high", "Claude Opus 5 High"),
        ],
    )];
    assert!(model_step_is(
        &map_pin_to_apply_steps(&exploded, thinking_pin(), true).expect("off"),
        "claude-opus-5-thinking-high"
    ));
    assert!(model_step_is(
        &map_pin_to_apply_steps(
            &exploded,
            "claude-opus-5-thinking|effort=high|fast=true",
            true
        )
        .expect("on"),
        "claude-opus-5-thinking-high-fast"
    ));
    assert!(model_step_is(
        &map_pin_to_apply_steps(&exploded, "claude-opus-5-thinking-high", true).expect("catalog"),
        "claude-opus-5-thinking-high"
    ));
}

#[test]
fn exploded_thinking_high_persist_id_matches_thinking_pin_issue_1013() {
    let exploded = vec![model_select(
        "composer-2.5",
        &[
            ("composer-2.5", "Composer"),
            ("claude-opus-5-thinking-high", "Claude Opus 5 Thinking High"),
            (
                "claude-opus-5-thinking-high-fast",
                "Claude Opus 5 Thinking High Fast",
            ),
            ("claude-opus-5-high", "Claude Opus 5 High"),
        ],
    )];
    let mut persist = exploded.clone();
    set_select_current(&mut persist[0], "claude-opus-5-thinking-high");
    assert_eq!(
        applied_model_id_for_persist(&persist).as_deref(),
        Ok(thinking_pin())
    );
    assert!(pin_satisfied(Some(&persist), thinking_pin(), true));
}

#[test]
fn persist_keeps_claude_default_model_effort_issue_1815() {
    let options = vec![
        model_select("default", &[("default", "Default"), ("haiku", "Haiku")]),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "xhigh",
            vec![opt("high", "high"), opt("xhigh", "xhigh")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
    ];
    assert_eq!(
        applied_model_id_for_persist(&options).as_deref(),
        Ok("default|effort=xhigh"),
        "issue #1815: effort on the Claude default model must survive restart"
    );
}

#[test]
fn claude_default_effort_pin_is_satisfied_issue_1815() {
    let options = vec![
        model_select("default", &[("default", "Default"), ("haiku", "Haiku")]),
        SessionConfigOption::select(
            "effort",
            "Effort",
            "xhigh",
            vec![opt("high", "high"), opt("xhigh", "xhigh")],
        )
        .category(SessionConfigOptionCategory::ThoughtLevel),
    ];
    assert!(
        pin_satisfied(Some(&options), "default|effort=xhigh", false),
        "issue #1815: the persisted Claude pin must match the options it came from"
    );
}
