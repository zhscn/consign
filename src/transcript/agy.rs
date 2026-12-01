use std::path::{Path, PathBuf};

use prost::Message;
use rusqlite::{Connection, OpenFlags};
use url::Url;

use super::jsonl::{
    JsonlAdapter, jsonl_material, line_fingerprint, recent_file_threads, session_files,
};
use super::{Context, Result, ThreadSummary, Value, home, valid_component};

pub(super) struct Agy;

impl JsonlAdapter for Agy {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let root = home()?.join(".gemini/antigravity-cli");
        let files = session_files(&root.join("brain"), 4, |path| {
            path.ends_with(".system_generated/logs/transcript_full.jsonl")
        })?;
        Ok(recent_file_threads("agy", files, |path| {
            let Some(id) = path
                .ancestors()
                .nth(3)
                .and_then(Path::file_name)
                .and_then(|id| id.to_str())
                .filter(|id| valid_component(id))
            else {
                return Ok(None);
            };
            let database = root.join("conversations").join(format!("{id}.db"));
            Ok(Some((id.into(), session_workspace(&database))))
        }))
    }

    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value {
        jsonl_material(
            path,
            "agy-transcript-full-jsonl",
            writer_version,
            "Each line is an observed transcript step. Use step_index for native ordering, source and type for classification, and content for rendered text. The transcript can omit database steps.",
            jsonl,
        )
    }

    fn source_path(&self, session_id: &str) -> Result<PathBuf> {
        Ok(home()?
            .join(".gemini/antigravity-cli/brain")
            .join(session_id)
            .join(".system_generated/logs/transcript_full.jsonl"))
    }

    fn user_input(
        &self,
        record: &Value,
        _line: u64,
        raw: &str,
    ) -> Result<Option<(String, String)>> {
        if record["source"] != "USER_EXPLICIT" || record["type"] != "USER_INPUT" {
            return Ok(None);
        }
        let step = record["step_index"]
            .as_u64()
            .context("agy input has no step_index")?;
        let text = record["content"].as_str().unwrap_or_default();
        Ok(Some((
            format!("S{step}-{}", line_fingerprint(raw)),
            text.into(),
        )))
    }

    fn model_output(&self, record: &Value) -> Option<String> {
        if record["source"] == "MODEL" && record["type"] == "PLANNER_RESPONSE" {
            return record["content"].as_str().map(str::to_owned);
        }
        None
    }
}

#[derive(Message)]
struct CortexTrajectoryMetadata {
    #[prost(string, repeated, tag = "7")]
    workspace_uris: Vec<String>,
}

fn session_workspace(database: &Path) -> Option<String> {
    let connection =
        Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let data: Vec<u8> = connection
        .query_row(
            "SELECT data FROM trajectory_metadata_blob WHERE id = 'main'",
            [],
            |row| row.get(0),
        )
        .ok()?;
    let metadata = CortexTrajectoryMetadata::decode(data.as_slice()).ok()?;
    let [workspace] = metadata.workspace_uris.as_slice() else {
        return None;
    };
    Url::parse(workspace)
        .ok()?
        .to_file_path()
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}
