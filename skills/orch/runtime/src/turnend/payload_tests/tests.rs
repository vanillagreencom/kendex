use super::Payload;
use serde_json::json;

#[test]
fn context_window_accepts_a_positive_whole_size_in_either_form() {
    for (window, expected) in [
        (json!(1_000_000), Some(1_000_000)),
        (
            json!({"context_window_size": 1_000_000, "used_percentage": 4.5}),
            Some(1_000_000),
        ),
        (json!(1_000_000.0), Some(1_000_000)),
        (json!({"context_window_size": 1_000_000.0}), Some(1_000_000)),
        (json!("1000000"), None),
        (json!({}), None),
        (json!({"context_window_size": "1000000"}), None),
        (json!({"context_window_size": 1.5}), None),
        (json!({"context_window_size": 0}), None),
        (json!({"context_window_size": -1}), None),
        (json!(true), None),
        (json!([1_000_000]), None),
        (json!(null), None),
    ] {
        let input = json!({"context_window": window}).to_string();
        match Payload::decode(input.as_bytes(), false) {
            Ok(payload) => {
                assert!(expected.is_some(), "accepted malformed input {input}");
                assert_eq!(payload.context_window, expected, "{input}");
            }
            Err(cause) => {
                assert!(expected.is_none(), "refused {input}: {}", cause.0);
                assert!(cause.0.contains("context_window"), "{}", cause.0);
            }
        }
    }
}
