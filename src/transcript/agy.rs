use std::path::{Path, PathBuf};

use super::jsonl::{JsonlAdapter, jsonl_material, line_fingerprint};
use super::{Context, Result, Value, home};

pub(super) struct Agy;

impl JsonlAdapter for Agy {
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
