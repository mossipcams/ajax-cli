pub const PLACEHOLDERS: [(&str, &str); 3] = [
    (
        "CLAUDE_CODE_OAUTH_TOKEN",
        "sk-ant-oat01-ajax-sandbox-placeholder",
    ),
    ("CURSOR_API_KEY", "ajax-sandbox-cursor-placeholder"),
    ("OPENCODE_API_KEY", "ajax-sandbox-opencode-placeholder"),
];

const CREDENTIAL_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "CURSOR_API_KEY",
    "CURSOR_AUTH_TOKEN",
    "OPENCODE_API_KEY",
    "GH_TOKEN",
    "GITHUB_TOKEN",
];

fn is_credential_key(key: &str) -> bool {
    CREDENTIAL_KEYS.contains(&key)
}

pub(super) fn with_placeholders(env: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = env
        .into_iter()
        .filter(|(key, _)| !is_credential_key(key))
        .collect();
    for (key, value) in PLACEHOLDERS {
        out.push((key.to_string(), value.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_env_is_only_placeholders() {
        assert_eq!(
            with_placeholders(Vec::new()),
            vec![
                (
                    "CLAUDE_CODE_OAUTH_TOKEN".to_string(),
                    "sk-ant-oat01-ajax-sandbox-placeholder".to_string(),
                ),
                (
                    "CURSOR_API_KEY".to_string(),
                    "ajax-sandbox-cursor-placeholder".to_string(),
                ),
                (
                    "OPENCODE_API_KEY".to_string(),
                    "ajax-sandbox-opencode-placeholder".to_string(),
                ),
            ]
        );
    }

    #[test]
    fn credential_values_removed_and_placeholders_once() {
        let env: Vec<(String, String)> = CREDENTIAL_KEYS
            .iter()
            .map(|key| (key.to_string(), format!("real-{key}")))
            .collect();
        let result = with_placeholders(env);
        for key in CREDENTIAL_KEYS {
            assert!(
                !result.iter().any(|(k, v)| k == *key && v.contains("real-")),
                "credential {key} should not retain real value"
            );
        }
        for (key, value) in PLACEHOLDERS {
            let count = result
                .iter()
                .filter(|(k, v)| k.as_str() == key && v.as_str() == value)
                .count();
            assert_eq!(count, 1, "placeholder {key} should appear exactly once");
        }
    }

    #[test]
    fn other_keys_preserve_order_and_value() {
        let env = vec![
            ("KEEP_A".to_string(), "a".to_string()),
            (
                "AJAX_DELEGATE_TOKEN".to_string(),
                "delegate-secret".to_string(),
            ),
            ("ANTHROPIC_API_KEY".to_string(), "drop-me".to_string()),
            ("KEEP_B".to_string(), "b".to_string()),
        ];
        let result = with_placeholders(env);
        assert_eq!(result.len(), 6);
        assert_eq!(result[0], ("KEEP_A".to_string(), "a".to_string()));
        assert_eq!(
            result[1],
            (
                "AJAX_DELEGATE_TOKEN".to_string(),
                "delegate-secret".to_string()
            )
        );
        assert_eq!(result[2], ("KEEP_B".to_string(), "b".to_string()));
        for (key, value) in PLACEHOLDERS {
            assert_eq!(
                result
                    .iter()
                    .filter(|(k, v)| k.as_str() == key && v.as_str() == value)
                    .count(),
                1
            );
        }
    }
}
