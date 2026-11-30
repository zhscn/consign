use std::{
    fs::File,
    io::{BufReader, Seek},
    process::Command,
};

use super::{
    Context, InputVisitor, ResolvedTranscript, Result, THREAD_LIST_LIMIT, ThreadSummary,
    TranscriptAdapter, UserInputAddress, Value, ensure, valid_component,
};

pub(super) struct OpenCode;

impl TranscriptAdapter for OpenCode {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let query = format!(
            "SELECT id, directory, time_updated FROM session ORDER BY time_updated DESC, id LIMIT {THREAD_LIST_LIMIT}"
        );
        let output = Command::new("opencode")
            .args(["db", &query, "--format", "json", "--pure"])
            .output()
            .context("run opencode from PATH")?;
        let output = if output.status.success() && !output.stdout.is_empty() {
            output
        } else {
            Command::new("opencode")
                .args([
                    "session",
                    "list",
                    "--max-count",
                    &THREAD_LIST_LIMIT.to_string(),
                    "--format",
                    "json",
                    "--pure",
                ])
                .output()
                .context("list OpenCode sessions")?
        };
        ensure!(
            output.status.success(),
            "OpenCode session list failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        if output.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<Value> =
            serde_json::from_slice(&output.stdout).context("invalid OpenCode session list")?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                let id = row["id"].as_str().filter(|id| valid_component(id))?;
                let modified = row["time_updated"]
                    .as_u64()
                    .or_else(|| row["updated"].as_u64())
                    .or_else(|| row["time"]["updated"].as_u64())?;
                Some(ThreadSummary::new(
                    "opencode",
                    id,
                    row["directory"].as_str(),
                    modified,
                ))
            })
            .take(THREAD_LIST_LIMIT)
            .collect())
    }

    fn resolve(&self, address: &UserInputAddress, include_raw: bool) -> Result<ResolvedTranscript> {
        let export = read_export(&address.session_id)?;
        let messages = export_messages(&export)?;
        let mut inputs = Vec::new();
        let mut start = None;
        let mut end = messages.len();
        let mut next_input_url = None;
        for (index, message) in messages.iter().enumerate() {
            let Some(id) = user_input_id(message)? else {
                continue;
            };
            if start.is_some() {
                end = index;
                next_input_url = Some(address.input_url(&id));
                break;
            }
            match address.input_id.as_deref() {
                None => inputs.push(address.input_summary(&id, &message_text(message))),
                Some(input_id) if id == input_id => start = Some(index),
                Some(_) => {}
            }
        }
        let Some(input_id) = address.input_id.as_deref() else {
            return Ok(ResolvedTranscript::List {
                url: address.collection_url(),
                inputs,
            });
        };
        let start = start.context("OpenCode user input not found")?;
        let url = address.input_url(input_id);
        if include_raw {
            return Ok(ResolvedTranscript::Raw {
                url,
                next_input_url,
                raw: serde_json::json!({
                    "source": format!("OpenCode session export {}", address.session_id),
                    "format": "opencode-session-export-json",
                    "writer_version": null,
                    "reading_hint": "messages contains the selected range in export order. Each record has info (including id and role) and parts (including text, reasoning and tool calls).",
                    "json": { "info": export["info"], "messages": messages[start..end] },
                }),
            });
        }
        Ok(ResolvedTranscript::Text {
            url,
            next_input_url,
            user_input: message_text(&messages[start]),
            model_outputs: messages[start + 1..end]
                .iter()
                .filter(|message| message["info"]["role"] == "assistant")
                .map(message_text)
                .filter(|text| !text.is_empty())
                .collect(),
        })
    }

    fn scan_inputs(
        &self,
        address: &UserInputAddress,
        _checkpoint: Option<&str>,
        visit: &mut InputVisitor<'_>,
    ) -> Result<Option<String>> {
        let export = read_export(&address.session_id)?;
        for message in export_messages(&export)? {
            if let Some(id) = user_input_id(message)? {
                visit(address.input_url(&id), &message_text(message))?;
            }
        }
        Ok(None)
    }
}

fn read_export(session_id: &str) -> Result<Value> {
    let (mut file, mut command) = opencode_export(&["export"], session_id)?;
    if !command.status.success() {
        (file, command) = opencode_export(&["session", "export"], session_id)?;
    }
    ensure!(
        command.status.success(),
        "OpenCode export failed: {}",
        String::from_utf8_lossy(&command.stderr).trim()
    );
    file.rewind()?;
    let export: Value =
        serde_json::from_reader(BufReader::new(file)).context("invalid OpenCode session export")?;
    ensure!(
        export["info"]["id"] == session_id,
        "OpenCode export does not match session {}",
        session_id
    );
    Ok(export)
}

fn export_messages(export: &Value) -> Result<&[Value]> {
    export["messages"]
        .as_array()
        .map(Vec::as_slice)
        .context("OpenCode export has no messages array")
}

fn user_input_id(message: &Value) -> Result<Option<String>> {
    if message["info"]["role"] != "user"
        || !opencode_parts(message).any(|part| {
            matches!(part["type"].as_str(), Some("text" | "file"))
                && part["synthetic"] != true
                && part["ignored"] != true
        })
    {
        return Ok(None);
    }
    let native_id = message["info"]["id"]
        .as_str()
        .filter(|id| id.len() <= 195 && valid_component(id))
        .context("OpenCode user message has no usable ID")?;
    Ok(Some(format!("item-{native_id}")))
}

fn message_text(message: &Value) -> String {
    opencode_parts(message)
        .filter(|part| {
            part["type"] == "text" && part["synthetic"] != true && part["ignored"] != true
        })
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn opencode_export(args: &[&str], session: &str) -> Result<(File, std::process::Output)> {
    let file = tempfile::tempfile().context("create temporary OpenCode export file")?;
    // OpenCode 1.19 can truncate large exports when stdout is a pipe.
    let output = Command::new("opencode")
        .args(args)
        .args([session, "--pure"])
        .stdout(file.try_clone()?)
        .output()
        .context("run opencode from PATH")?;
    Ok((file, output))
}

fn opencode_parts(message: &Value) -> impl Iterator<Item = &Value> {
    message["parts"].as_array().into_iter().flatten()
}
