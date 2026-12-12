use serde_json::Value;
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::process::ExitCode;
use std::sync::OnceLock;

pub type Result<T = ExitCode> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const HISTORY: &str = "Historical conversation context follows";
const STOP: &str = "Wait for Stop control test";

pub fn print_line(text: &str) -> Result {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{text}")?;
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}

pub fn emit(value: &Value) -> Result<()> {
    print_line(&value.to_string())?;
    Ok(())
}

// A fresh identity per process lets the switch journeys tell a restarted harness from a reused one.
pub fn process() -> &'static str {
    static PROCESS: OnceLock<String> = OnceLock::new();
    PROCESS.get_or_init(|| {
        let state = RandomState::new();
        format!(
            "{:016x}{:016x}",
            state.hash_one(std::process::id()),
            state.hash_one(std::time::SystemTime::now())
        )
    })
}

pub fn current_message(text: &str) -> &str {
    text.rsplit_once("\nNew user message:\n")
        .map_or(text, |(_, message)| message)
}

pub fn is_stop_request(text: &str) -> bool {
    current_message(text).contains(STOP)
}

pub fn describe(harness: &str, turn: u32, text: &str) -> String {
    let marker = text
        .rmatch_indices("switch-test:")
        .map(|(index, prefix)| {
            text[index + prefix.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(64)
                .collect::<String>()
        })
        .find(|marker| !marker.is_empty())
        .unwrap_or_else(|| "none".to_owned());
    let count = text.matches(HISTORY).count();
    let context = if count == 0 { "no" } else { "yes" };
    format!(
        "{harness} fixture turn {turn}. History context: {context}. History blocks: {count}. Marker: {marker}. Process: {}.",
        process()
    )
}

// Joins the text parts of a content array, or returns a plain string as is.
pub fn text_parts(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

// Splits a reply into two streamed deltas at its middle character.
pub fn halves(reply: &str) -> [&str; 2] {
    let middle = reply
        .char_indices()
        .nth(reply.chars().count() / 2)
        .map_or(reply.len(), |(index, _)| index);
    [&reply[..middle], &reply[middle..]]
}
