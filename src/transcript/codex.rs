use std::{
    io::BufRead,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

use super::jsonl::{
    JsonlAdapter, first_record, jsonl_material, line_fingerprint, open_plain_jsonl,
    open_zstd_jsonl, recent_file_threads,
};
use super::{
    Context, Result, ThreadSummary, Value, bail, config_root, ensure, text_parts, valid_component,
};

pub(super) struct Codex;

impl JsonlAdapter for Codex {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let root = config_root("CODEX_HOME", ".codex")?;
        let mut files = Vec::new();
        for dir in ["sessions", "archived_sessions"].map(|name| root.join(name)) {
            if dir.try_exists()? {
                for entry in rollout_files(&dir) {
                    files.push(entry?.into_path());
                }
            }
        }
        recent_file_threads("codex", files, |path| {
            let Some(record) = first_record(self, path)? else {
                return Ok(None);
            };
            let payload = &record["payload"];
            let Some(id) = payload["id"].as_str().filter(|id| valid_component(id)) else {
                return Ok(None);
            };
            if record["type"] != "session_meta"
                || payload["parent_thread_id"].is_string()
                || payload["source"].get("subagent").is_some()
                || codex_source(&root, id)? != path
            {
                return Ok(None);
            }
            Ok(Some((
                id.into(),
                payload["cwd"].as_str().map(str::to_owned),
            )))
        })
    }

    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value {
        jsonl_material(
            path,
            "codex-rollout-jsonl",
            writer_version,
            "Each line is a rollout record with type and payload. Read event_msg for presentation events and response_item for model history and tool records.",
            jsonl,
        )
    }

    fn source_path(&self, session_id: &str) -> Result<PathBuf> {
        codex_source(&config_root("CODEX_HOME", ".codex")?, session_id)
    }

    fn open_reader(&self, path: &Path) -> Result<Box<dyn BufRead>> {
        if path.extension().is_some_and(|ext| ext == "zst") {
            open_zstd_jsonl(path)
        } else {
            open_plain_jsonl(path)
        }
    }

    fn user_input(&self, record: &Value, line: u64, raw: &str) -> Result<Option<(String, String)>> {
        if record["type"] != "event_msg" {
            return Ok(None);
        }
        let payload = &record["payload"];
        let item = &payload["item"];
        if payload["type"] == "user_message" {
            let text = payload["message"]
                .as_str()
                .context("Codex user_message has no message text")?;
            return Ok(Some((
                format!("L{line}-{}", line_fingerprint(raw)),
                text.into(),
            )));
        }
        if payload["type"] == "item_completed" && item["type"] == "UserMessage" {
            return Ok(Some((
                item["id"]
                    .as_str()
                    .filter(|id| id.len() <= 195 && valid_component(id))
                    .map_or_else(
                        || format!("L{line}-{}", line_fingerprint(raw)),
                        |id| format!("item-{id}"),
                    ),
                text_parts(item),
            )));
        }
        Ok(None)
    }

    fn model_output(&self, record: &Value) -> Option<String> {
        if record["type"] != "event_msg" {
            return None;
        }
        let payload = &record["payload"];
        let item = &payload["item"];
        if payload["type"] == "agent_message" {
            return payload["message"].as_str().map(str::to_owned);
        }
        if payload["type"] == "item_completed" && item["type"] == "AgentMessage" {
            return Some(text_parts(item));
        }
        None
    }

    fn header(&self, session_id: &str, record: &Value) -> Result<Option<String>> {
        ensure!(
            record["type"] == "session_meta" && record["payload"]["id"] == session_id,
            "Codex rollout header does not match session {session_id}"
        );
        Ok(record["payload"]["cli_version"].as_str().map(str::to_owned))
    }
}

fn rollout_files(dir: &Path) -> impl Iterator<Item = Result<walkdir::DirEntry>> {
    WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    return Some(Err(error).with_context(|| format!("scan {}", dir.display())));
                }
            };
            let filename = entry.file_name().to_string_lossy();
            (entry.file_type().is_file()
                && filename.starts_with("rollout-")
                && (filename.ends_with(".jsonl") || filename.ends_with(".jsonl.zst")))
            .then_some(Ok(entry))
        })
}

fn codex_source(root: &Path, session: &str) -> Result<PathBuf> {
    let suffix = format!("-{session}.jsonl");
    let compressed_suffix = format!("{suffix}.zst");
    for name in ["sessions", "archived_sessions"] {
        let dir = root.join(name);
        if !dir.try_exists()? {
            continue;
        }
        let mut found: Option<PathBuf> = None;
        for entry in rollout_files(&dir) {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy();
            if !(filename.ends_with(&suffix) || filename.ends_with(&compressed_suffix)) {
                continue;
            }
            if let Some(previous) = &found {
                let path = entry.path();
                if previous.with_extension("") == path
                    && previous.extension().is_some_and(|ext| ext == "zst")
                {
                    found = Some(entry.into_path());
                } else if !(path.extension().is_some_and(|ext| ext == "zst")
                    && path.with_extension("") == *previous)
                {
                    bail!("multiple Codex rollouts match session {session}");
                }
            } else {
                found = Some(entry.into_path());
            }
        }
        if let Some(path) = found {
            return Ok(path);
        }
    }
    bail!(
        "Codex rollout for session {session} not found under {}",
        root.display()
    );
}
