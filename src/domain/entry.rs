//! What a harness's transcript holds, as entries: what the user, the agent
//! and the tools said.

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Entry {
    User(String),
    Assistant(String),
    /// A tool call, folded: its name and a short hint of its input.
    Tool(String),
}

/// Whether a prompt in claude's session came from an agent or a background
/// task, not from the user: a subagent's report, or the notice that a task
/// ended. Claude submits both as prompts.
pub fn from_agent(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("<agent-message") || t.starts_with("<task-notification")
}

/// The text between `<name>` and `</name>`.
pub(crate) fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    Some(rest.split_once(&format!("</{name}>"))?.0.trim())
}

/// `Bash: Build and run unit tests`, `Read: src/main.rs`.
pub(crate) fn fold(name: &str, input: &serde_json::Value) -> String {
    let hint = [
        "description",
        "file_path",
        "path",
        "pattern",
        "command",
        "query",
        "url",
        "prompt",
    ]
    .iter()
    .find_map(|k| input[*k].as_str())
    .unwrap_or_default();
    let hint: String = hint.lines().next().unwrap_or_default().chars().take(80).collect();
    if hint.is_empty() {
        name.to_string()
    } else {
        format!("{name}: {hint}")
    }
}
