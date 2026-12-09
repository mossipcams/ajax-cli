use super::classify_prompt_terminal;
use super::PromptTerminalOutcome::{Cancelled, Failed, Success};
use serde_json::json;

const UNSOLICITED_CANCEL: &str =
    "RetriableError: [canceled] http/2 stream closed with error code CANCEL (0x8)";

#[test]
fn classify_prompt_terminal_maps_each_result_to_outcome() {
    let cases = [
        (Ok(json!({ "stopReason": "end_turn" })), false, Success),
        (Err("context canceled".to_string()), true, Cancelled),
        (Err(UNSOLICITED_CANCEL.to_string()), false, Failed),
        (Err("prompt failed".to_string()), false, Failed),
    ];
    for (result, cancel, expected) in cases {
        assert_eq!(classify_prompt_terminal(&result, cancel), expected);
    }
}
