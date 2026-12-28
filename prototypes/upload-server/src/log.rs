use serde_json::{Map, Value, json};
use std::io::Write;

fn line(level: &str, event: &str, fields: Value) -> String {
    let mut m = Map::new();
    m.insert("time".into(), json!(jiff::Timestamp::now().to_string()));
    m.insert("level".into(), json!(level));
    m.insert("event".into(), json!(event));
    if let Value::Object(extra) = fields {
        m.extend(extra);
    }
    // serde_json escapes control characters, so one event is always one line.
    Value::Object(m).to_string()
}

pub fn info(event: &str, fields: Value) {
    let _ = writeln!(std::io::stdout().lock(), "{}", line("info", event, fields));
}

pub fn warn(event: &str, fields: Value) {
    let _ = writeln!(std::io::stdout().lock(), "{}", line("warn", event, fields));
}

/// Faults that need the operator.
pub fn error(event: &str, fields: Value) {
    let _ = writeln!(std::io::stderr().lock(), "{}", line("error", event, fields));
}

#[cfg(test)]
mod tests {
    #[test]
    fn client_text_cannot_forge_a_line() {
        let l = super::line(
            "info",
            "x",
            serde_json::json!({"v": "a\n{\"event\":\"fake\"}"}),
        );
        assert_eq!(l.lines().count(), 1);
        let v: serde_json::Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["event"], "x");
    }
}
