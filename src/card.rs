//! What the human is shown before approving a call. It leaves nothing out: a field we did not show
//! is a field nobody approved.

use serde::Serialize;
use serde_json::Value;

use crate::gate::ToolCall;

/// Tools whose `command` is the whole point, and reads best as itself.
const COMMAND_TOOLS: [&str; 2] = ["Bash", "apply_patch"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Card {
    pub text: String,
    /// Every other argument, by name, as JSON.
    pub details: Vec<(String, String)>,
}

impl Card {
    /// Made here and not in the page, because JavaScript would round large numbers.
    pub fn of(call: &ToolCall) -> Self {
        if COMMAND_TOOLS.contains(&call.tool.as_str())
            && let Value::Object(fields) = &call.input
            && let Some(Value::String(command)) = fields.get("command")
        {
            let others = fields.iter().filter(|(name, _)| *name != "command");
            let details = others.map(|(name, value)| (name.clone(), value.to_string())).collect();
            return Self { text: command.clone(), details };
        }
        Self { text: format!("{:#}", call.input), details: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::{Purpose, Vendor};
    use serde_json::json;

    fn card(tool: &str, input: Value) -> Card {
        Card::of(&ToolCall {
            vendor: Vendor::Claude,
            purpose: Purpose::Run,
            tool: tool.into(),
            input,
            cwd: "/".into(),
        })
    }

    #[test]
    fn a_shell_command_reads_as_itself_and_keeps_its_other_arguments() {
        let shown = card("Bash", json!({ "command": "rm \"x\"", "description": "List files", "timeout": 5 }));
        assert_eq!(shown.text, "rm \"x\"");
        let expected = [("description", "\"List files\""), ("timeout", "5")];
        assert_eq!(shown.details, expected.map(|(name, value)| (name.into(), value.into())));
    }

    #[test]
    fn any_other_tool_shows_all_its_arguments_exactly() {
        let input = json!({ "command": "preview", "description": "a title", "id": 12345678901234567890u64 });
        let shown = card("mcp__notes__add", input);
        for part in ["preview", "a title", "12345678901234567890"] {
            assert!(shown.text.contains(part), "{part} is missing from {}", shown.text);
        }
        assert_eq!(
            card("Bash", json!({ "command": ["rm"] })).text,
            "{\n  \"command\": [\n    \"rm\"\n  ]\n}"
        );
    }
}
