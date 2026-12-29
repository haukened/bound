//! One JSON object for each line. Nothing here may name a file, key, address of a page or person.
use std::io::Write;

use serde_json::{Map, Value, json};

fn line(level: &str, event: &str, fields: Value) -> String {
    let mut all = Map::new();
    all.insert("time".into(), json!(jiff::Timestamp::now().to_string()));
    all.insert("level".into(), json!(level));
    all.insert("event".into(), json!(event));
    if let Value::Object(more) = fields {
        all.extend(more);
    }
    // Control characters are escaped, so one event is always one line.
    Value::Object(all).to_string()
}

/// Something ordinary.
pub fn info(event: &str, fields: Value) {
    let _ = writeln!(std::io::stdout().lock(), "{}", line("info", event, fields));
}

/// Something that the operator or a tool may act on.
pub fn warn(event: &str, fields: Value) {
    let _ = writeln!(std::io::stdout().lock(), "{}", line("warn", event, fields));
}

/// A fault that needs the operator.
pub fn error(event: &str, fields: Value) {
    let _ = writeln!(std::io::stderr().lock(), "{}", line("error", event, fields));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    #[test]
    fn text_from_clients_cannot_forge_a_line() {
        let line = super::line("info", "x", serde_json::json!({"v": "a\n{\"event\":\"fake\"}"}));
        assert_eq!(line.lines().count(), 1);
        let read: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(read["event"], "x");
    }
}
