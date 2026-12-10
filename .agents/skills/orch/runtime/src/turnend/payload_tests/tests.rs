use super::Payload;
use serde_json::json;

#[test]
fn context_window_accepts_a_positive_whole_size_in_either_form() {
    for (window, expected) in [
        (json!(1_000_000), Ok(Some(1_000_000))),
        (
            json!({"context_window_size": 1_000_000, "used_percentage": 4.5}),
            Ok(Some(1_000_000)),
        ),
        (json!(1_000_000.0), Ok(Some(1_000_000))),
        (
            json!({"context_window_size": 1_000_000.0}),
            Ok(Some(1_000_000)),
        ),
        (json!("1000000"), Err(())),
        (json!({}), Err(())),
        (json!({"context_window_size": "1000000"}), Err(())),
        (json!({"context_window_size": 1.5}), Err(())),
        (json!({"context_window_size": 0}), Err(())),
        (json!({"context_window_size": -1}), Err(())),
        (json!(true), Err(())),
        (json!([1_000_000]), Err(())),
        (json!(null), Ok(None)),
    ] {
        let input = json!({"context_window": window}).to_string();
        match Payload::decode(input.as_bytes(), false) {
            Ok(payload) => {
                assert_eq!(Ok(payload.context_window), expected, "{input}");
            }
            Err(cause) => {
                assert_eq!(expected, Err(()), "refused {input}: {}", cause.0);
                assert!(cause.0.contains("context_window"), "{}", cause.0);
            }
        }
    }
}
