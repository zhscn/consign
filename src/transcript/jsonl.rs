use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use super::{ResolvedUserInputs, TranscriptAdapter, UserInputAddress};

pub(super) trait JsonlAdapter {
    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value;

    fn source_path(&self, session_id: &str) -> Result<PathBuf>;

    fn open_reader(&self, path: &Path) -> Result<Box<dyn BufRead>> {
        open_plain_jsonl(path)
    }

    fn user_input(&self, record: &Value, line: u64, raw: &str) -> Result<Option<(String, String)>>;
    fn model_output(&self, record: &Value) -> Option<String>;

    fn header(&self, _session_id: &str, _record: &Value) -> Result<Option<String>> {
        Ok(None)
    }

    fn writer_version<'a>(&self, _record: &'a Value) -> Option<&'a str> {
        None
    }
}

impl<T: JsonlAdapter> TranscriptAdapter for T {
    fn resolve(&self, address: &UserInputAddress, include_raw: bool) -> Result<ResolvedUserInputs> {
        let path = self.source_path(&address.session_id)?;
        let reader = self.open_reader(&path)?;
        read_input_section(self, address, path, reader, include_raw)
    }
}

pub(super) fn open_plain_jsonl(path: &Path) -> Result<Box<dyn BufRead>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let size = file.metadata()?.len();
    Ok(Box::new(BufReader::new(file.take(size))))
}

pub(super) fn open_zstd_jsonl(path: &Path) -> Result<Box<dyn BufRead>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    Ok(Box::new(BufReader::new(zstd::stream::read::Decoder::new(
        file,
    )?)))
}

fn read_input_section<A: JsonlAdapter>(
    adapter: &A,
    address: &UserInputAddress,
    path: PathBuf,
    mut reader: impl BufRead,
    include_raw: bool,
) -> Result<ResolvedUserInputs> {
    let mut writer_version = None;
    let mut line = 0;
    let mut raw = String::new();
    let mut inputs = Vec::new();
    let mut selected_input = None;
    let mut next_input_url = None;
    let mut model_outputs = Vec::new();
    let mut jsonl = String::new();
    while reader.read_line(&mut raw)? != 0 && raw.ends_with('\n') {
        line += 1;
        let record: Value = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON at {}:{line}", path.display()))?;
        if line == 1 {
            writer_version = adapter.header(&address.session_id, &record)?;
        }
        if include_raw && selected_input.is_none() && writer_version.is_none() {
            writer_version = adapter.writer_version(&record).map(str::to_owned);
        }
        if let Some((id, text)) = adapter.user_input(&record, line, &raw)? {
            if selected_input.is_some() {
                next_input_url = Some(address.input_url(&id));
                break;
            }
            match address.input_id.as_deref() {
                None => inputs.push(address.input_summary(&id, &text)),
                Some(input_id) if id == input_id => {
                    selected_input = Some(text);
                    if include_raw {
                        jsonl.push_str(&raw);
                    }
                }
                Some(_) => {}
            }
        } else if selected_input.is_some() {
            if include_raw {
                jsonl.push_str(&raw);
            } else {
                model_outputs.extend(
                    adapter
                        .model_output(&record)
                        .filter(|text| !text.is_empty()),
                );
            }
        }
        raw.clear();
    }
    let Some(input_id) = address.input_id.as_deref() else {
        return Ok(ResolvedUserInputs::List {
            url: address.collection_url(),
            inputs,
        });
    };
    let user_input = selected_input
        .context("user input not found or its recorded location no longer matches")?;
    let url = address.input_url(input_id);
    if include_raw {
        Ok(ResolvedUserInputs::Raw {
            url,
            raw: adapter.raw_material(&path, writer_version, jsonl),
            next_input_url,
        })
    } else {
        Ok(ResolvedUserInputs::Text {
            url,
            user_input,
            model_outputs,
            next_input_url,
        })
    }
}

pub(super) fn jsonl_material(
    path: &Path,
    format: &str,
    writer_version: Option<String>,
    reading_hint: &str,
    jsonl: String,
) -> Value {
    serde_json::json!({
        "source": path.display().to_string(),
        "format": format,
        "writer_version": writer_version,
        "reading_hint": reading_hint,
        "jsonl": jsonl,
    })
}

pub(super) fn find_project_transcript(
    root: &Path,
    matches: impl Fn(&str) -> bool,
) -> Result<PathBuf> {
    let mut found = None;
    for entry in WalkDir::new(root)
        .min_depth(2)
        .max_depth(2)
        .follow_links(false)
    {
        let entry = entry.with_context(|| format!("scan {}", root.display()))?;
        if entry.file_type().is_file() && entry.file_name().to_str().is_some_and(&matches) {
            ensure!(
                found.is_none(),
                "multiple transcripts match under {}",
                root.display()
            );
            found = Some(entry.into_path());
        }
    }
    found.with_context(|| format!("session transcript not found under {}", root.display()))
}

pub(super) fn line_fingerprint(raw: &str) -> String {
    let line = raw.trim_end_matches('\n').trim_end_matches('\r');
    format!("{:x}", Sha256::digest(line.as_bytes()))
}
