use std::path::{Path, PathBuf};

use super::jsonl::{
    JsonlAdapter, find_project_transcript, first_record, jsonl_material, line_fingerprint,
    recent_file_threads, session_files,
};
use super::{Result, ThreadSummary, Value, config_root, text_parts, valid_component};

pub(super) struct ClaudeCode;

impl JsonlAdapter for ClaudeCode {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let root = config_root("CLAUDE_CONFIG_DIR", ".claude")?.join("projects");
        let files = session_files(&root, 2, |path| {
            path.extension().is_some_and(|ext| ext == "jsonl")
        })?;
        recent_file_threads("claude-code", files, |path| {
            let Some(id) = path
                .file_stem()
                .and_then(|id| id.to_str())
                .filter(|id| valid_component(id))
            else {
                return Ok(None);
            };
            if !self.source_path(id).is_ok_and(|source| source == path) {
                return Ok(None);
            }
            let Some(record) = first_record(self, path)? else {
                return Ok(None);
            };
            Ok(Some((id.into(), record["cwd"].as_str().map(str::to_owned))))
        })
    }

    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value {
        jsonl_material(
            path,
            "claude-code-transcript-jsonl",
            writer_version,
            "Read type and message.content. User-role records can carry tool results or internal context. uuid and parentUuid identify linked records.",
            jsonl,
        )
    }

    fn source_path(&self, session_id: &str) -> Result<PathBuf> {
        let root = config_root("CLAUDE_CONFIG_DIR", ".claude")?.join("projects");
        let filename = format!("{session_id}.jsonl");
        find_project_transcript(&root, |name| name == filename)
    }

    fn user_input(&self, record: &Value, line: u64, raw: &str) -> Result<Option<(String, String)>> {
        Ok(is_user_input(record).then(|| {
            (
                record["uuid"]
                    .as_str()
                    .filter(|id| id.len() <= 195 && valid_component(id))
                    .map_or_else(
                        || format!("L{line}-{}", line_fingerprint(raw)),
                        |id| format!("item-{id}"),
                    ),
                text_parts(&record["message"]),
            )
        }))
    }

    fn model_output(&self, record: &Value) -> Option<String> {
        (record["type"] == "assistant" && record["isSidechain"] != true)
            .then(|| text_parts(&record["message"]))
    }

    fn writer_version<'a>(&self, record: &'a Value) -> Option<&'a str> {
        record["version"].as_str()
    }
}

fn is_user_input(record: &Value) -> bool {
    let content = &record["message"]["content"];
    record["type"] == "user"
        && record["isMeta"] != true
        && record["isSidechain"] != true
        && record["isCompactSummary"] != true
        && (content.is_string()
            || content.as_array().is_some_and(|blocks| {
                !blocks.is_empty() && blocks.iter().all(|block| block["type"] != "tool_result")
            }))
}
