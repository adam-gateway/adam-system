//! Short live pieces (`orch_agui_proto::short`): every golden stream comes back as it was, a piece that continues the
//! last one is its words alone, and nothing else is shortened.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::PathBuf;

use orch_agui_proto::compact;
use orch_agui_proto::short::{Expander, Shortener};
use serde_json::{Value, json};

fn piece(kind: &str, id: &str, offset: u64, delta: &str) -> Value {
    json!({
        "type": kind, "messageId": id, "delta": delta, "subagentRunId": "sub-2",
        "metadata": {"vymalo.live": {"offset": offset}},
    })
}

fn words(id: &str, offset: u64, delta: &str) -> Value {
    piece("TEXT_MESSAGE_CONTENT", id, offset, delta)
}

/// What goes on the wire for `events`, after checking that a reader gets `events` back.
fn wire(events: &[Value]) -> Vec<Value> {
    let (mut shortener, mut expander) = (Shortener::new(), Expander::new());
    events
        .iter()
        .map(|event| {
            let short = shortener.shorten(event.clone());
            assert_eq!(expander.expand(short.clone()).as_ref(), Some(event));
            short
        })
        .collect()
}

#[test]
fn a_piece_that_continues_the_last_one_is_its_words_alone() {
    let status =
        json!({"type": "ACTIVITY_SNAPSHOT", "messageId": "e", "activityType": "x", "content": {}});
    let events = [
        words("m", 0, "Fib"),
        words("m", 3, "onacci 🦀"),
        // another event in between leaves the base as it is; 🦀 is two UTF-16 code units
        status.clone(),
        words("m", 12, ""),
        words("m", 12, "é"),
        words("m", 13, "!"),
    ];
    assert_eq!(
        wire(&events),
        [
            events[0].clone(),
            json!("onacci 🦀"),
            status,
            json!(""),
            json!("é"),
            json!("!"),
        ]
    );
}

#[test]
fn a_piece_that_says_anything_else_goes_whole() {
    let mut last = words("m", 4, "e");
    last["metadata"]["vymalo.live"]["final"] = json!(true);
    let mut other_run = words("m", 4, "e");
    other_run["subagentRunId"] = json!("sub-3");
    let mut plain = words("m", 4, "e");
    plain.as_object_mut().unwrap().remove("metadata");
    for (why, event) in [
        ("the text again from the start", words("m", 0, "abcde")),
        ("a gap", words("m", 9, "e")),
        ("another message", words("n", 4, "e")),
        (
            "the reasoning lane",
            piece("REASONING_MESSAGE_CONTENT", "m", 4, "e"),
        ),
        ("the log's last word", last),
        ("another run", other_run),
        ("a piece that is not live", plain),
    ] {
        let events = [words("m", 0, "abcd"), event.clone()];
        assert_eq!(wire(&events)[1], event, "{why}");
    }
    // and reasoning is shortened in its own turn
    let reasoning = |offset, delta| piece("REASONING_MESSAGE_CONTENT", "r", offset, delta);
    assert_eq!(wire(&[reasoning(0, "a"), reasoning(1, "b")])[1], json!("b"));
}

#[test]
fn a_live_piece_that_is_a_resume_point_moves_both_sides() {
    let mut shortener = Shortener::new();
    let mut expander = Expander::new();
    let first = words("m", 0, "abcd");
    let point = words("n", 0, "x");
    let then = words("m", 4, "e");
    assert_eq!(shortener.shorten(first.clone()), first);
    shortener.whole(&point);
    let wire = shortener.shorten(then.clone());
    assert_eq!(wire, then, "it does not continue `n`");
    for event in [first, point, wire] {
        assert_eq!(expander.expand(event.clone()), Some(event));
    }
}

#[test]
fn words_with_no_piece_before_them_are_not_an_event() {
    assert_eq!(Expander::new().expand(json!("lost")), None);
}

#[test]
fn every_golden_stream_comes_back_as_it_was() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/api/examples/agui");
    let mut shortened = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".agui.json") {
            continue;
        }
        let golden: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let Value::Array(frames) = golden else {
            continue;
        };
        let events: Vec<Value> = frames
            .iter()
            .filter(|frame| frame.get("id").is_none())
            .filter_map(|frame| frame.get("event").cloned())
            .collect();
        shortened += wire(&events).iter().filter(|e| e.is_string()).count();
    }
    assert!(shortened >= 2, "the goldens hold live pieces: {shortened}");
}

#[test]
fn a_long_answer_is_at_most_a_quarter_of_the_compact_stream() {
    let id = "019b5c1e-7a40-7c1e-9d57-2f1b8f3f9a10";
    let events: Vec<Value> = (0..125)
        .map(|n| words(id, n * 16, "sixteen letters."))
        .collect();
    let size = |events: &[Value]| {
        let mut out = Vec::new();
        for event in events {
            compact::encode_value(None, event, &mut out).unwrap();
        }
        out.len()
    };
    let (whole, short) = (size(&events), size(&wire(&events)));
    println!("125 pieces of 16 letters: {whole} bytes whole, {short} short");
    assert!(short * 4 <= whole, "{short} of {whole}");
}
