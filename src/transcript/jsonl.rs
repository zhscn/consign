use std::{
    cmp::Reverse,
    collections::HashSet,
    fs::{File, Metadata},
    io::{BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use super::{
    InputVisitor, ResolvedTranscript, THREAD_LIST_LIMIT, ThreadSummary, TranscriptAdapter,
    UserInputAddress, valid_component,
};

pub(super) trait JsonlAdapter {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>>;
    fn raw_material(&self, path: &Path, writer_version: Option<String>, jsonl: String) -> Value;

    fn source_path(&self, session_id: &str) -> Result<PathBuf>;

    fn open_reader(&self, path: &Path) -> Result<Box<dyn BufRead>> {
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        let size = file.metadata()?.len();
        jsonl_reader(file.take(size), self.is_compressed(path))
    }

    fn is_compressed(&self, _path: &Path) -> bool {
        false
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
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>> {
        JsonlAdapter::recent_threads(self)
    }

    fn resolve(&self, address: &UserInputAddress, include_raw: bool) -> Result<ResolvedTranscript> {
        let path = self.source_path(&address.session_id)?;
        let reader = self.open_reader(&path)?;
        read_input_section(self, address, path, reader, include_raw)
    }
    fn scan_inputs(
        &self,
        address: &UserInputAddress,
        checkpoint: Option<&str>,
        visit: &mut InputVisitor<'_>,
    ) -> Result<Option<String>> {
        scan_jsonl(self, address, checkpoint, visit)
    }
}

fn jsonl_reader<'a>(reader: impl Read + 'a, compressed: bool) -> Result<Box<dyn BufRead + 'a>> {
    if compressed {
        Ok(Box::new(BufReader::new(zstd::stream::read::Decoder::new(
            reader,
        )?)))
    } else {
        Ok(Box::new(BufReader::new(reader)))
    }
}

fn read_input_section<A: JsonlAdapter>(
    adapter: &A,
    address: &UserInputAddress,
    path: PathBuf,
    mut reader: impl BufRead,
    include_raw: bool,
) -> Result<ResolvedTranscript> {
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
        return Ok(ResolvedTranscript::List {
            url: address.collection_url(),
            inputs,
        });
    };
    let user_input = selected_input
        .context("user input not found or its recorded location no longer matches")?;
    let url = address.input_url(input_id);
    if include_raw {
        Ok(ResolvedTranscript::Raw {
            url,
            raw: adapter.raw_material(&path, writer_version, jsonl),
            next_input_url,
        })
    } else {
        Ok(ResolvedTranscript::Text {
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
        let Some(entry) = walk_entry(entry, root)? else {
            continue;
        };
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

pub(super) fn session_files(
    root: &Path,
    depth: usize,
    matches: impl Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>> {
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(root)
        .min_depth(depth)
        .max_depth(depth)
        .follow_links(false)
    {
        let Some(entry) = walk_entry(entry, root)? else {
            continue;
        };
        if entry.file_type().is_file() && matches(entry.path()) {
            files.push(entry.into_path());
        }
    }
    Ok(files)
}

pub(super) fn walk_entry(
    entry: walkdir::Result<walkdir::DirEntry>,
    root: &Path,
) -> Result<Option<walkdir::DirEntry>> {
    match entry {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.depth() > 0 => {
            eprintln!("Warning: skip entry under {}: {error}", root.display());
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("scan {}", root.display())),
    }
}

pub(super) fn first_record(adapter: &impl JsonlAdapter, path: &Path) -> Result<Option<Value>> {
    let mut line = String::new();
    adapter.open_reader(path)?.read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .with_context(|| format!("read {}", path.display()))
        .map(Some)
}

pub(super) fn recent_file_threads(
    harness: &str,
    files: impl IntoIterator<Item = PathBuf>,
    metadata: impl Fn(&Path) -> Result<Option<(String, Option<String>)>>,
) -> Vec<ThreadSummary> {
    let mut candidates = Vec::new();
    for path in files {
        match path.metadata().and_then(|metadata| metadata.modified()) {
            Ok(modified) => candidates.push((Reverse(modified), path)),
            Err(error) => eprintln!(
                "Warning: skip {harness} candidate {}: {error}",
                path.display()
            ),
        }
    }
    candidates.sort_unstable();

    let mut threads = Vec::new();
    let mut seen = HashSet::new();
    for (Reverse(modified), path) in candidates {
        let (id, cwd) = match metadata(&path) {
            Ok(Some(thread)) => thread,
            Ok(None) => continue,
            Err(error) => {
                eprintln!(
                    "Warning: skip {harness} candidate {}: {error:#}",
                    path.display()
                );
                continue;
            }
        };
        if !valid_component(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let modified_at_ms = modified
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        threads.push(ThreadSummary::new(
            harness,
            &id,
            cwd.as_deref(),
            modified_at_ms,
        ));
        if threads.len() == THREAD_LIST_LIMIT {
            break;
        }
    }
    threads
}

const CHECKPOINT_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    version: u32,
    offset: u64,
    line: u64,
    digest: [u8; 32],
}

fn scan_jsonl(
    adapter: &impl JsonlAdapter,
    address: &UserInputAddress,
    checkpoint: Option<&str>,
    visit: &mut InputVisitor<'_>,
) -> Result<Option<String>> {
    let path = adapter.source_path(&address.session_id)?;
    scan_jsonl_path(adapter, address, &path, checkpoint, visit)
}

fn scan_jsonl_path(
    adapter: &impl JsonlAdapter,
    address: &UserInputAddress,
    path: &Path,
    checkpoint: Option<&str>,
    visit: &mut InputVisitor<'_>,
) -> Result<Option<String>> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let before = file.metadata()?;
    let compressed = adapter.is_compressed(path);
    let mut digest = Sha256::new();
    let (mut offset, mut line) = (0, 0);

    // Plain logs can resume after verifying already processed bytes.
    if !compressed
        && let Some(prior) =
            checkpoint.and_then(|value| serde_json::from_str::<Checkpoint>(value).ok())
        && prior.version == CHECKPOINT_VERSION
        && (1..=before.len()).contains(&prior.offset)
    {
        digest = read_prefix(&mut file, prior.offset)?;
        if digest.clone().finalize().as_slice() == prior.digest {
            (offset, line) = (prior.offset, prior.line);
        } else {
            file.rewind()?;
            digest = Sha256::new();
        }
    }

    {
        let mut reader = jsonl_reader((&mut file).take(before.len() - offset), compressed)?;
        let mut raw = String::new();
        while reader.read_line(&mut raw)? != 0 && raw.ends_with('\n') {
            line += 1;
            let record: Value = serde_json::from_str(&raw)
                .with_context(|| format!("invalid JSON at {}:{line}", path.display()))?;
            if line == 1 {
                adapter.header(&address.session_id, &record)?;
            }
            if let Some((id, text)) = adapter.user_input(&record, line, &raw)? {
                visit(address.input_url(&id), &text)?;
            }
            if !compressed {
                digest.update(raw.as_bytes());
                offset += raw.len() as u64;
            }
            raw.clear();
        }
    }
    ensure!(line > 0, "log has no complete record");
    let digest = digest.finalize().into();
    verify_scan(
        &mut file,
        path,
        &before,
        (!compressed).then_some((offset, digest)),
    )?;
    if compressed {
        return Ok(None);
    }
    Ok(Some(serde_json::to_string(&Checkpoint {
        version: CHECKPOINT_VERSION,
        offset,
        line,
        digest,
    })?))
}

fn read_prefix(file: &mut File, mut remaining: u64) -> Result<Sha256> {
    let mut digest = Sha256::new();
    let mut bytes = [0; 64 * 1024];
    while remaining > 0 {
        let limit = remaining.min(bytes.len() as u64) as usize;
        file.read_exact(&mut bytes[..limit])
            .context("read log prefix")?;
        digest.update(&bytes[..limit]);
        remaining -= limit as u64;
    }
    Ok(digest)
}

fn verify_scan(
    file: &mut File,
    path: &Path,
    before: &Metadata,
    prefix: Option<(u64, [u8; 32])>,
) -> Result<()> {
    let after = file.metadata()?;
    let at_path = path.metadata()?;
    if same_snapshot(before, &after)? && same_snapshot(before, &at_path)? {
        return Ok(());
    }

    let (offset, digest) = prefix.context("compressed log changed during scan; retry")?;
    ensure!(
        same_file(before, &after)
            && same_file(before, &at_path)
            && after.len() >= before.len()
            && at_path.len() >= after.len()
            && at_path.len() > before.len(),
        "log changed during scan; retry"
    );

    // Growth alone does not prove an append. Recheck the bytes that produced
    // the results, leaving any newly completed lines for the next scan.
    file.rewind()?;
    let verified = read_prefix(file, offset)?.finalize();
    let verified_at_path = path.metadata()?;
    ensure!(
        verified.as_slice() == digest
            && same_file(before, &verified_at_path)
            && (verified_at_path.len() > at_path.len()
                || same_snapshot(&at_path, &verified_at_path)?),
        "log changed during scan; retry"
    );
    Ok(())
}

#[cfg(unix)]
fn same_file(before: &Metadata, after: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (before.dev(), before.ino()) == (after.dev(), after.ino())
}

#[cfg(not(unix))]
fn same_file(_before: &Metadata, _after: &Metadata) -> bool {
    true
}

fn same_snapshot(before: &Metadata, after: &Metadata) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.ctime(), before.ctime_nsec()) != (after.ctime(), after.ctime_nsec()) {
            return Ok(false);
        }
    }
    Ok(same_file(before, after)
        && before.len() == after.len()
        && before.modified()? == after.modified()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::codex::Codex;
    use std::{fs::OpenOptions, io::Write};

    const HEADER: &str = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"test\"}}\n";

    fn input(text: &str) -> String {
        format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\",\"message\":\"{text}\"}}}}\n"
        )
    }

    fn address() -> UserInputAddress {
        UserInputAddress {
            harness: "codex".into(),
            session_id: "test".into(),
            input_id: None,
        }
    }

    #[test]
    fn discovery_skips_missing_files_and_invalid_headers() -> Result<()> {
        let root = tempfile::tempdir()?;
        let valid = root.path().join("valid.jsonl");
        let invalid = root.path().join("invalid.jsonl");
        std::fs::write(&valid, HEADER)?;
        std::fs::write(&invalid, "invalid JSON\n")?;
        let threads = recent_file_threads(
            "codex",
            [root.path().join("missing.jsonl"), invalid, valid],
            |path| {
                Ok(first_record(&Codex, path)?.and_then(|record| {
                    record["payload"]["id"].as_str().map(|id| (id.into(), None))
                }))
            },
        );
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].session_id, "test");
        Ok(())
    }

    #[test]
    fn appending_during_scan_leaves_the_new_input_for_the_next_scan() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rollout.jsonl");
        let second = input("second");
        std::fs::write(
            &path,
            format!("{HEADER}{}{}", input("first"), second.trim_end()),
        )?;
        let mut seen = Vec::new();
        let checkpoint = scan_jsonl_path(&Codex, &address(), &path, None, &mut |_, text| {
            seen.push(text.to_owned());
            OpenOptions::new()
                .append(true)
                .open(&path)?
                .write_all(b"\n")?;
            Ok(())
        })?;
        assert_eq!(seen, ["first"]);

        scan_jsonl_path(
            &Codex,
            &address(),
            &path,
            checkpoint.as_deref(),
            &mut |_, text| {
                seen.push(text.to_owned());
                Ok(())
            },
        )?;
        assert_eq!(seen, ["first", "second"]);
        Ok(())
    }

    #[test]
    fn rejects_growth_that_rewrites_the_processed_prefix() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("rollout.jsonl");
        std::fs::write(&path, format!("{HEADER}{}", input("first")))?;
        let result = scan_jsonl_path(&Codex, &address(), &path, None, &mut |_, _| {
            std::fs::write(
                &path,
                format!("{HEADER}{}{}", input("other"), input("second")),
            )?;
            Ok(())
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            "log changed during scan; retry"
        );
        Ok(())
    }
}
