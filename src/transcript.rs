mod agy;
mod claude_code;
mod codex;
mod dsh;
mod jsonl;
mod opencode;
mod pi;

use std::{env, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use url::Url;

pub(crate) struct UserInputAddress {
    harness: String,
    session_id: String,
    input_id: Option<String>,
}

impl UserInputAddress {
    pub(crate) fn is_single_input(&self) -> bool {
        self.input_id.is_some()
    }

    pub(crate) fn thread_key(&self) -> (&str, &str) {
        (&self.harness, &self.session_id)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ResolvedTranscript {
    Threads {
        url: String,
        threads: Vec<ThreadSummary>,
    },
    List {
        url: String,
        inputs: Vec<UserInputSummary>,
    },
    Text {
        url: String,
        user_input: String,
        model_outputs: Vec<String>,
        next_input_url: Option<String>,
    },
    Raw {
        url: String,
        raw: Value,
        next_input_url: Option<String>,
    },
}

#[derive(Serialize)]
pub struct ThreadSummary {
    pub(crate) session_id: String,
    pub(crate) cwd: Option<String>,
    pub(crate) modified_at_ms: u64,
    pub(crate) inputs_url: String,
}

#[derive(Serialize)]
pub struct UserInputSummary {
    pub(crate) url: String,
    preview: String,
}

const THREAD_LIST_LIMIT: usize = 20;

impl ThreadSummary {
    fn new(harness: &str, session_id: &str, cwd: Option<&str>, modified_at_ms: u64) -> Self {
        Self {
            session_id: session_id.into(),
            cwd: cwd.map(str::to_owned),
            modified_at_ms,
            inputs_url: inputs_url(harness, session_id),
        }
    }
}

impl UserInputAddress {
    fn parse(raw: &str, url: &Url) -> Result<Self> {
        let segments = url.path_segments().context("expected a hierarchical URL")?;
        let segments: Vec<_> = segments.collect();
        let (harness_name, session_id, input_id) = match segments.as_slice() {
            [harness, session, "user_input"] => (*harness, *session, None),
            [harness, session, "user_input", input] => (*harness, *session, Some(*input)),
            _ => bail!("expected consign://harness/<harness>/<session_id>/user_input[/<id>]"),
        };
        ensure!(
            valid_component(session_id) && input_id.is_none_or(valid_component),
            "invalid session or input ID"
        );
        let address = Self {
            harness: harness_name.into(),
            session_id: session_id.into(),
            input_id: input_id.map(str::to_owned),
        };
        ensure!(
            raw == match input_id {
                Some(id) => address.input_url(id),
                None => address.collection_url(),
            },
            "expected a canonical Consign input URL"
        );
        Ok(address)
    }

    fn collection_url(&self) -> String {
        inputs_url(&self.harness, &self.session_id)
    }

    fn input_url(&self, input_id: &str) -> String {
        format!("{}/{input_id}", self.collection_url())
    }

    fn input_summary(&self, id: &str, text: &str) -> UserInputSummary {
        let mut chars = text.chars();
        let mut preview: String = chars.by_ref().take(120).collect();
        if chars.next().is_some() {
            preview.push('…');
        }
        UserInputSummary {
            url: self.input_url(id),
            preview,
        }
    }
}

fn inputs_url(harness: &str, session_id: &str) -> String {
    format!("consign://harness/{harness}/{session_id}/user_input")
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is unset")
}

fn config_root(variable: &str, default: &str) -> Result<PathBuf> {
    match env::var_os(variable) {
        Some(root) => Ok(PathBuf::from(root)),
        None => Ok(home()?.join(default)),
    }
}

fn text_parts(item: &Value) -> String {
    if let Some(text) = item["content"].as_str() {
        return text.into();
    }
    let parts = item["content"].as_array().into_iter().flatten();
    parts
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn thread_list_harness<'a>(raw: &str, url: &'a Url) -> Result<Option<&'a str>> {
    let Some(harness) = url
        .path()
        .strip_prefix('/')
        .filter(|path| !path.contains('/'))
    else {
        return Ok(None);
    };
    ensure!(
        raw == format!("consign://harness/{harness}"),
        "expected a canonical Consign thread list URL"
    );
    Ok(Some(harness))
}

pub(crate) fn recent_threads(harness: &str) -> Result<Vec<ThreadSummary>> {
    let adapter =
        adapter_for(harness).with_context(|| format!("unsupported harness: {harness}"))?;
    adapter.recent_threads()
}

pub fn resolve(raw: &str, url: &Url, include_raw: bool) -> Result<ResolvedTranscript> {
    let address = UserInputAddress::parse(raw, url)?;
    ensure!(
        !include_raw || address.input_id.is_some(),
        "--raw requires a single user input URL"
    );
    let adapter = adapter_for(&address.harness)
        .with_context(|| format!("unsupported harness: {}", address.harness))?;
    adapter.resolve(&address, include_raw)
}

fn adapter_for(name: &str) -> Option<&'static dyn TranscriptAdapter> {
    match name {
        "agy" => Some(&agy::Agy),
        "claude-code" => Some(&claude_code::ClaudeCode),
        "codex" => Some(&codex::Codex),
        "dsh" => Some(&dsh::Dsh),
        "opencode" => Some(&opencode::OpenCode),
        "pi" => Some(&pi::Pi),
        _ => None,
    }
}

pub(crate) fn session_inputs(harness: &str, session_id: &str) -> Result<ResolvedTranscript> {
    let adapter =
        adapter_for(harness).with_context(|| format!("unsupported harness: {harness}"))?;
    ensure!(valid_component(session_id), "invalid session ID");
    let address = UserInputAddress {
        harness: harness.into(),
        session_id: session_id.into(),
        input_id: None,
    };
    adapter.resolve(&address, false)
}

type InputVisitor<'a> = dyn FnMut(String, &str) -> Result<()> + 'a;

trait TranscriptAdapter {
    fn recent_threads(&self) -> Result<Vec<ThreadSummary>>;
    fn resolve(&self, address: &UserInputAddress, include_raw: bool) -> Result<ResolvedTranscript>;
    fn scan_inputs(
        &self,
        address: &UserInputAddress,
        checkpoint: Option<&str>,
        visit: &mut InputVisitor<'_>,
    ) -> Result<Option<String>>;
}

pub(crate) fn parse_input_link(raw: &str, url: &Url, single: bool) -> Result<UserInputAddress> {
    let address = parse_input_address(raw, url)?;
    ensure!(
        address.input_id.is_some() == single,
        "expected {}",
        if single {
            "a user input URL"
        } else {
            "a user input collection URL"
        }
    );
    Ok(address)
}

pub(crate) fn parse_input_address(raw: &str, url: &Url) -> Result<UserInputAddress> {
    let address = UserInputAddress::parse(raw, url)?;
    ensure!(
        adapter_for(&address.harness).is_some(),
        "unsupported harness: {}",
        address.harness
    );
    Ok(address)
}

pub(crate) fn scan_inputs(
    address: &UserInputAddress,
    checkpoint: Option<&str>,
    mut visit: impl FnMut(String, &str) -> Result<()>,
) -> Result<Option<String>> {
    let adapter = adapter_for(&address.harness)
        .with_context(|| format!("unsupported harness: {}", address.harness))?;
    adapter.scan_inputs(address, checkpoint, &mut visit)
}
