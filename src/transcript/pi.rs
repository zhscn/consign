use std::path::{Path, PathBuf};

use super::jsonl::{
    JsonlAdapter, find_project_transcript, first_record, jsonl_material, line_fingerprint,
    recent_file_threads, session_files,
};
use super::{Result, ThreadSummary, Value, config_root, ensure, text_parts, valid_component};

pub(super) struct Pi;

impl JsonlAdapter for Pi {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let root = config_root("PI_CODING_AGENT_DIR", ".pi/agent")?.join("sessions");
        let files = session_files(&root, 2, |path| {
            path.extension().is_some_and(|ext| ext == "jsonl")
        })?;
        recent_file_threads("pi", files, |path| {
            let Some(record) = first_record(self, path)? else {
                return Ok(None);
            };
            let Some(id) = record["id"].as_str().filter(|id| valid_component(id)) else {
                return Ok(None);
            };
            if record["type"] != "session"
                || !self.source_path(id).is_ok_and(|source| source == path)
            {
                return Ok(None);
            }
            Ok(Some((id.into(), record["cwd"].as_str().map(str::to_owned))))
        })
    }

    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value {
        jsonl_material(
            path,
            "pi-session-jsonl",
            writer_version,
            "Read message.role and message.content on message entries. id and parentId describe the branch tree; this section follows file order.",
            jsonl,
        )
    }

    fn source_path(&self, session_id: &str) -> Result<PathBuf> {
        let root = config_root("PI_CODING_AGENT_DIR", ".pi/agent")?.join("sessions");
        let suffix = format!("_{session_id}.jsonl");
        find_project_transcript(&root, |name| name.ends_with(&suffix))
    }

    fn user_input(&self, record: &Value, line: u64, raw: &str) -> Result<Option<(String, String)>> {
        Ok(
            (record["type"] == "message" && record["message"]["role"] == "user").then(|| {
                (
                    record["id"]
                        .as_str()
                        .filter(|id| id.len() <= 195 && valid_component(id))
                        .map_or_else(
                            || format!("L{line}-{}", line_fingerprint(raw)),
                            |id| format!("item-{id}"),
                        ),
                    text_parts(&record["message"]),
                )
            }),
        )
    }

    fn model_output(&self, record: &Value) -> Option<String> {
        (record["type"] == "message" && record["message"]["role"] == "assistant")
            .then(|| text_parts(&record["message"]))
    }

    fn header(&self, session_id: &str, record: &Value) -> Result<Option<String>> {
        ensure!(
            record["type"] == "session" && record["id"] == session_id,
            "Pi session header does not match session {session_id}"
        );
        Ok(None)
    }
}
