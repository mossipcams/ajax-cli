use std::io::Cursor;
use std::sync::mpsc;

use serde_json::json;
use serde_json::Value;

use super::jsonl_process::{read_stdout_lines_bounded, JsonlRecord};

const CAP: usize = 16;

fn drain(input: Vec<u8>) -> Vec<JsonlRecord> {
    let (sender, receiver) = mpsc::channel();
    read_stdout_lines_bounded(Cursor::new(input), &sender, CAP);
    drop(sender);
    receiver.iter().collect()
}

fn check(records: &[JsonlRecord], plan: &[(&str, Option<&Value>)]) {
    assert_eq!(records.len(), plan.len());
    for (index, (kind, value)) in plan.iter().enumerate() {
        match (*kind, value) {
            ("record", Some(expected)) => match &records[index] {
                JsonlRecord::Record(got) => assert_eq!(got, *expected),
                other => panic!("expected Record at {index}, got {other:?}"),
            },
            ("error", None) => match &records[index] {
                JsonlRecord::Error(text) => assert!(text.contains("exceeds"), "got {text}"),
                other => panic!("expected Error at {index}, got {other:?}"),
            },
            ("exit", None) => assert!(matches!(records[index], JsonlRecord::Exited)),
            _ => panic!("bad plan entry"),
        }
    }
}

#[test]
fn bounded_stdout_reader_table() {
    let short = b"{\"a\":1}".to_vec();
    let mut sandwiched = short.clone();
    sandwiched.push(b'\n');
    sandwiched.extend(std::iter::repeat_n(b'x', 40));
    sandwiched.push(b'\n');
    sandwiched.extend(&short);
    sandwiched.push(b'\n');

    let mut twin_oversized = vec![b'z'; 30];
    twin_oversized.push(b'\n');
    twin_oversized.extend(std::iter::repeat_n(b'w', 30));
    twin_oversized.push(b'\n');

    let mut unicode = b"{\"s\":\"a".to_vec();
    unicode.extend([0xE2, 0x80, 0xA8]);
    unicode.extend(b"b\"}\n");

    for (label, input, plan) in [
        (
            "short_valid",
            b"{\"a\":1}\n{\"b\":2}\n".to_vec(),
            vec![
                ("record", Some(&json!({ "a": 1 }))),
                ("record", Some(&json!({ "b": 2 }))),
                ("exit", None),
            ],
        ),
        (
            "sandwiched_oversized",
            sandwiched,
            vec![
                ("record", Some(&json!({ "a": 1 }))),
                ("error", None),
                ("record", Some(&json!({ "a": 1 }))),
                ("exit", None),
            ],
        ),
        (
            "exact_cap",
            b"{\"a\":\"12345678\"}\n".to_vec(),
            vec![
                ("record", Some(&json!({ "a": "12345678" }))),
                ("exit", None),
            ],
        ),
        (
            "over_cap",
            b"{\"a\":\"123456789\"}\n".to_vec(),
            vec![("error", None), ("exit", None)],
        ),
        (
            "final_oversized_no_lf",
            vec![b'y'; 40],
            vec![("error", None), ("exit", None)],
        ),
        (
            "twin_oversized",
            twin_oversized,
            vec![("error", None), ("error", None), ("exit", None)],
        ),
        (
            "crlf",
            b"{\"c\":3}\r\n".to_vec(),
            vec![("record", Some(&json!({ "c": 3 }))), ("exit", None)],
        ),
        (
            "unicode_line_sep",
            unicode,
            vec![
                ("record", Some(&json!({ "s": "a\u{2028}b" }))),
                ("exit", None),
            ],
        ),
    ] {
        if label == "exact_cap" {
            assert_eq!(input.len() - 1, CAP);
        }
        if label == "over_cap" {
            assert_eq!(input.len() - 1, CAP + 1);
        }
        check(&drain(input), &plan);
    }
}
