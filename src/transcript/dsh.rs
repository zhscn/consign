use std::io::BufRead;

use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use super::jsonl::{
    JsonlAdapter, first_record, jsonl_material, line_fingerprint, open_plain_jsonl,
    open_zstd_jsonl, recent_file_threads, session_files,
};
use super::{
    Context, Result, ThreadSummary, Value, config_root, ensure, text_parts, valid_component,
};

pub(super) struct Dsh;

impl JsonlAdapter for Dsh {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        let root = config_root("DSH_HOME", ".dsh")?.join("sessions");
        let files = session_files(&root, 3, |path| {
            path.file_name()
                .is_some_and(|name| name == "session.v4.jsonl" || name == "session.v4.jsonl.zstd")
        })?;
        recent_file_threads("dsh", files, |path| {
            let Some(record) = first_record(self, path)? else {
                return Ok(None);
            };
            let Some(id) = record["id"].as_str().filter(|id| valid_component(id)) else {
                return Ok(None);
            };
            if record["origin"] == "subagent"
                || self.header(id, &record).is_err()
                || !dsh_source(&root, id).is_ok_and(|source| source == path)
            {
                return Ok(None);
            }
            Ok(Some((id.into(), record["cwd"].as_str().map(str::to_owned))))
        })
    }

    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value {
        jsonl_material(
            path,
            "dsh-session-v4-jsonl",
            writer_version,
            "Each line is a persisted DSH event. Read type and data. A user/message is human-authored when data.source.kind is user. assistant/message carries content blocks under data.message.content.",
            jsonl,
        )
    }

    fn source_path(&self, session_id: &str) -> Result<PathBuf> {
        dsh_source(
            &config_root("DSH_HOME", ".dsh")?.join("sessions"),
            session_id,
        )
    }

    fn open_reader(&self, path: &Path) -> Result<Box<dyn BufRead>> {
        if path.extension().is_some_and(|ext| ext == "zstd") {
            open_zstd_jsonl(path)
        } else {
            open_plain_jsonl(path)
        }
    }

    fn user_input(&self, record: &Value, line: u64, raw: &str) -> Result<Option<(String, String)>> {
        Ok(
            (record["type"] == "user/message" && record["data"]["source"]["kind"] == "user").then(
                || {
                    let message = &record["data"];
                    (
                        message["id"]
                            .as_str()
                            .filter(|id| id.len() <= 195 && valid_component(id))
                            .map_or_else(
                                || format!("L{line}-{}", line_fingerprint(raw)),
                                |id| format!("item-{id}"),
                            ),
                        text_parts(message),
                    )
                },
            ),
        )
    }

    fn model_output(&self, record: &Value) -> Option<String> {
        if record["type"] != "assistant/message" {
            return None;
        }
        let message = &record["data"]["message"];
        let text = message["content"]
            .as_array()?
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Some(text)
    }

    fn header(&self, session_id: &str, record: &Value) -> Result<Option<String>> {
        ensure!(
            record["type"] == "session" && record["version"] == 4 && record["id"] == session_id,
            "DSH v4 session header does not match session {session_id}"
        );
        Ok(None)
    }
}

fn dsh_source(root: &Path, session: &str) -> Result<PathBuf> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root)
        .min_depth(3)
        .max_depth(3)
        .follow_links(false)
    {
        let entry = entry.with_context(|| format!("scan {}", root.display()))?;
        if !entry.file_type().is_file()
            || entry
                .path()
                .parent()
                .and_then(Path::file_name)
                .is_none_or(|dir| dir != session)
        {
            continue;
        }
        let filename = entry.file_name().to_string_lossy();
        let filename = filename.strip_suffix(".zstd").unwrap_or(&filename);
        if let Some(version) = filename
            .strip_prefix("session.v")
            .and_then(|name| name.strip_suffix(".jsonl"))
            .and_then(|version| version.parse::<u32>().ok())
        {
            files.push((version, entry.into_path()));
        } else if filename == "session.jsonl" {
            files.push((0, entry.into_path()));
        }
    }
    let version = files
        .iter()
        .map(|(version, _)| *version)
        .max()
        .with_context(|| format!("DSH session {session} not found under {}", root.display()))?;
    ensure!(
        version == 4,
        "unsupported DSH session format v{version}, expected v4"
    );
    let mut matches = files
        .into_iter()
        .filter(|(candidate, _)| *candidate == version);
    let (_, path) = matches.next().context("DSH session file not found")?;
    ensure!(
        matches.next().is_none(),
        "multiple DSH session files match {session}"
    );
    Ok(path)
}
