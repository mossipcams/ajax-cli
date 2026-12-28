use super::SessionStorage;

const MAX_LEN: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReplyLine {
    text: String,
    question: bool,
}

pub(crate) fn attach_last_replies_to_cockpit(
    storage: &SessionStorage,
    cockpit: &mut serde_json::Value,
) {
    let Some(cards) = cockpit.get("cards").and_then(serde_json::Value::as_array) else {
        return;
    };
    let mut handles: Vec<String> = Vec::new();
    for card in cards {
        if card
            .get("session_capable")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            continue;
        }
        if card.get("status").and_then(serde_json::Value::as_str) == Some("running") {
            continue;
        }
        if let Some(handle) = card
            .get("qualified_handle")
            .and_then(serde_json::Value::as_str)
        {
            if !handles.iter().any(|existing| existing == handle) {
                handles.push(handle.to_string());
            }
        }
    }
    if handles.is_empty() {
        return;
    }
    let Ok(messages) = storage.registry_store().latest_chat_messages(&handles) else {
        return;
    };
    let Some(cards) = cockpit
        .get_mut("cards")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for card in cards {
        let Some(handle) = card
            .get("qualified_handle")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Some((role, text)) = messages.get(&handle) else {
            continue;
        };
        if role != "assistant" && role != "agent" {
            continue;
        }
        let Some(line) = reply_line(text) else {
            continue;
        };
        if line.question
            && card
                .get("status_explanation")
                .and_then(serde_json::Value::as_str)
                == Some(ajax_core::ui_state::SUMMARY_RESPONSE_READY)
        {
            if let Some(map) = card.as_object_mut() {
                map.insert(
                    "status_explanation".to_string(),
                    serde_json::json!(ajax_core::ui_state::SUMMARY_ASKED_QUESTION),
                );
            }
        }
        if let Some(map) = card.as_object_mut() {
            map.insert("last_reply".to_string(), serde_json::json!(line.text));
        }
    }
}

fn reply_line(text: &str) -> Option<ReplyLine> {
    let mut in_fence = false;
    let mut last: Option<&str> = None;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() || trimmed.starts_with('|') {
            continue;
        }
        if trimmed.chars().all(|c| !c.is_alphanumeric()) {
            continue;
        }
        last = Some(raw);
    }
    let cleaned = clean_line(last?);
    if cleaned.is_empty() {
        return None;
    }
    let question = cleaned
        .trim_end_matches([' ', '\t', '\r', '\n', ')', '"', '\'', '*', '_'])
        .ends_with('?');
    let mut text = cleaned;
    if question || text.chars().count() > MAX_LEN {
        text = last_sentence(&text);
    }
    if text.chars().count() > MAX_LEN {
        let truncated: String = text.chars().take(MAX_LEN - 1).collect();
        text = format!("{truncated}…");
    }
    if text.is_empty() {
        return None;
    }
    Some(ReplyLine { text, question })
}

fn last_sentence(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut last_split: Option<usize> = None;
    for (index, &byte) in bytes.iter().enumerate() {
        if matches!(byte, b'.' | b'!' | b'?') && bytes.get(index + 1) == Some(&b' ') {
            last_split = Some(index + 1);
        }
    }
    match last_split {
        Some(start) => text[start..].trim_start().to_string(),
        None => text.to_string(),
    }
}

fn clean_line(raw: &str) -> String {
    let mut line = raw.trim();
    loop {
        let trimmed = line.trim_start();
        line = trimmed;
        if trimmed.starts_with('#') {
            let marker_end = trimmed
                .chars()
                .take_while(|c| *c == '#')
                .map(char::len_utf8)
                .sum::<usize>();
            if trimmed[marker_end..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
            {
                line = &trimmed[marker_end..];
            } else {
                break;
            }
        } else if let Some(rest) = trimmed.strip_prefix('>') {
            line = rest;
        } else if trimmed.len() >= 2
            && matches!(trimmed.as_bytes()[0], b'-' | b'*' | b'+')
            && trimmed[1..].chars().next().is_some_and(char::is_whitespace)
        {
            line = &trimmed[1..];
        } else if let Some(end) = numbered_marker_end(trimmed) {
            line = &trimmed[end..];
        } else {
            break;
        }
        line = line.trim_start();
    }
    let without_links = strip_links(line);
    let cleaned = without_links
        .replace("**", "")
        .replace("__", "")
        .replace('`', "");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn numbered_marker_end(text: &str) -> Option<usize> {
    let digits = text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = &text[digits..];
    let mut chars = rest.chars();
    if !matches!(chars.next()?, '.' | ')') {
        return None;
    }
    chars
        .next()
        .is_some_and(char::is_whitespace)
        .then_some(digits + 1)
}

fn strip_links(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let Some(close_rel) = rest[open..].find(']') else {
            result.push_str(rest);
            break;
        };
        let close = open + close_rel;
        if rest[close + 1..].starts_with('(') {
            if let Some(paren_rel) = rest[close + 1..].find(')') {
                result.push_str(&rest[..open]);
                result.push_str(&rest[open + 1..close]);
                rest = &rest[close + 1 + paren_rel + 1..];
                continue;
            }
        }
        result.push_str(&rest[..open + 1]);
        rest = &rest[open + 1..];
    }
    result.push_str(rest);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ajax_core::registry::{ExecutionCommit, NewRun};
    use std::collections::BTreeMap;

    #[test]
    fn reply_line_cases() {
        let long_word = "word ".repeat(40);
        let long_input = format!("{long_word}Done. Final answer.");
        let cases: Vec<(&str, Option<(&str, bool)>)> = vec![
            ("first line\nsecond line", Some(("second line", false))),
            (
                "All done. Should I continue?",
                Some(("Should I continue?", true)),
            ),
            ("Done.\n```\ncode only\n```", Some(("Done.", false))),
            (
                "- **Bold** [link](https://example.com) done",
                Some(("Bold link done", false)),
            ),
            ("1. Numbered item", Some(("Numbered item", false))),
            ("3.5 seconds faster", Some(("3.5 seconds faster", false))),
            ("-5 degrees", Some(("-5 degrees", false))),
            ("## Next steps", Some(("Next steps", false))),
            (&long_input, Some(("Final answer.", false))),
            ("```\nonly code\n```", None),
            ("---\n| a | b |\n", None),
            ("Done?   ", Some(("Done?", true))),
        ];
        for (input, expected) in cases {
            let actual = reply_line(input).map(|line| (line.text, line.question));
            let expected = expected.map(|(text, question)| (text.to_string(), question));
            assert_eq!(actual, expected, "input: {input:?}");
        }
    }

    #[test]
    fn reply_line_non_ascii_cut_safely() {
        let input = "café ".repeat(40);
        let result = reply_line(&input).unwrap();
        assert_eq!(result.text.chars().count(), MAX_LEN);
        assert_eq!(result.text, format!("{}café…", "café ".repeat(31)));
    }

    #[test]
    fn reply_line_long_text_cut_keeps_char_boundary() {
        let result = reply_line(&"é".repeat(200)).unwrap();
        assert_eq!(result.text.chars().count(), MAX_LEN);
        assert!(result.text.ends_with('…'));
    }

    fn message(role: &str, text: &str) -> String {
        serde_json::json!({
            "type": "message",
            "role": role,
            "text": text,
        })
        .to_string()
    }

    fn seed_run(storage: &SessionStorage, run_id: &str, task_id: &str, events: Vec<String>) {
        let store = storage.registry_store();
        store
            .create_run(&NewRun {
                run_id: run_id.into(),
                task_id: task_id.into(),
                harness: "codex".into(),
                model: "model".into(),
                created_unix_ms: 1234,
            })
            .unwrap();
        store
            .commit_execution(&ExecutionCommit {
                run_id: run_id.into(),
                events,
                ..Default::default()
            })
            .unwrap();
    }

    #[test]
    fn attach_last_replies_covers_card_outcomes() {
        let base = std::env::temp_dir().join(format!(
            "ajax-last-reply-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        ));
        std::fs::create_dir_all(&base).unwrap();
        let storage = SessionStorage::under(base.clone());
        seed_run(
            &storage,
            "run-question",
            "web/question",
            vec![message("assistant", "Finished. Should I ship it?")],
        );
        seed_run(
            &storage,
            "run-plain",
            "web/plain",
            vec![message("assistant", "All done.")],
        );
        seed_run(
            &storage,
            "run-running",
            "web/running",
            vec![message("assistant", "Working answer")],
        );
        seed_run(
            &storage,
            "run-user",
            "web/user",
            vec![
                message("assistant", "Earlier"),
                message("user", "follow-up"),
            ],
        );
        seed_run(
            &storage,
            "run-nonchat",
            "web/nonchat",
            vec![message("assistant", "Non chat")],
        );
        let mut cockpit = serde_json::json!({
            "cards": [
                {
                    "qualified_handle": "web/question",
                    "session_capable": true,
                    "status": "idle",
                    "status_explanation": ajax_core::ui_state::SUMMARY_RESPONSE_READY
                },
                {
                    "qualified_handle": "web/plain",
                    "session_capable": true,
                    "status": "idle",
                    "status_explanation": ajax_core::ui_state::SUMMARY_RESPONSE_READY
                },
                {
                    "qualified_handle": "web/running",
                    "session_capable": true,
                    "status": "running",
                    "status_explanation": ajax_core::ui_state::SUMMARY_RESPONSE_READY
                },
                {
                    "qualified_handle": "web/user",
                    "session_capable": true,
                    "status": "idle",
                    "status_explanation": ajax_core::ui_state::SUMMARY_RESPONSE_READY
                },
                {
                    "qualified_handle": "web/nonchat",
                    "session_capable": false,
                    "status": "idle",
                    "status_explanation": ajax_core::ui_state::SUMMARY_RESPONSE_READY
                }
            ]
        });
        attach_last_replies_to_cockpit(&storage, &mut cockpit);
        let cards = cockpit["cards"].as_array().unwrap();
        let by_handle: BTreeMap<&str, &serde_json::Value> = cards
            .iter()
            .map(|card| (card["qualified_handle"].as_str().unwrap(), card))
            .collect();
        assert_eq!(
            by_handle["web/question"]["last_reply"],
            serde_json::json!("Should I ship it?")
        );
        assert_eq!(
            by_handle["web/question"]["status_explanation"],
            serde_json::json!(ajax_core::ui_state::SUMMARY_ASKED_QUESTION)
        );
        assert_eq!(
            by_handle["web/plain"]["last_reply"],
            serde_json::json!("All done.")
        );
        assert_eq!(
            by_handle["web/plain"]["status_explanation"],
            serde_json::json!(ajax_core::ui_state::SUMMARY_RESPONSE_READY)
        );
        assert!(by_handle["web/running"].get("last_reply").is_none());
        assert!(by_handle["web/user"].get("last_reply").is_none());
        assert!(by_handle["web/nonchat"].get("last_reply").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
}
