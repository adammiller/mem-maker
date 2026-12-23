//! Removing secrets from recorded responses before they reach the repository.

use serde_json::Value;

/// Keys whose values are never written to a fixture.
const SECRET_KEYS: &[&str] = &[
    "sid",
    "did",
    "passwd",
    "password",
    "synotoken",
    "token",
    "cookie",
    "cookies",
    "session_id",
    "cache_key",
];

/// Replace secret values with a stable placeholder, recursively.
///
/// Only the *values* change: the keys stay, so the recorded file still shows that a `sid` field
/// exists and what shape it has, which is all the tests need. File names, times and ids are left
/// alone — they are what makes a fixture realistic — and the recorder reports them so committing
/// them is a decision rather than an accident.
#[must_use]
pub fn scrub(value: &Value) -> Value {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, child)| {
                let scrubbed = if is_secret(key) {
                    Value::String(format!("<{key}>"))
                } else {
                    scrub(child)
                };
                (key.clone(), scrubbed)
            })
            .collect(),
        Value::Array(items) => items.iter().map(scrub).collect(),
        other => other.clone(),
    }
}

fn is_secret(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SECRET_KEYS.iter().any(|secret| lower == *secret)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::scrub;

    #[test]
    fn secrets_are_replaced_but_their_names_survive() {
        let recorded = json!({
            "success": true,
            "data": {
                "sid": "abc123",
                "did": "device-1",
                "is_portal_port": false,
                "list": [{ "id": 42, "filename": "IMG_0001.JPG" }]
            }
        });

        let clean = scrub(&recorded);
        assert_eq!(clean["data"]["sid"], json!("<sid>"));
        assert_eq!(clean["data"]["did"], json!("<did>"));
        // Everything that is not a secret is left exactly as recorded.
        assert_eq!(clean["data"]["is_portal_port"], json!(false));
        assert_eq!(clean["data"]["list"][0]["id"], json!(42));
        assert_eq!(clean["data"]["list"][0]["filename"], json!("IMG_0001.JPG"));
    }

    #[test]
    fn secret_matching_ignores_case_and_does_not_reach_into_values() {
        let recorded = json!({ "SID": "abc", "note": "the sid is abc" });
        let clean = scrub(&recorded);
        assert_eq!(clean["SID"], json!("<SID>"));
        assert_eq!(clean["note"], json!("the sid is abc"));
    }
}
