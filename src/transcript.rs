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

struct UserInputAddress {
    harness: String,
    session_id: String,
    input_id: String,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ResolvedUserInput {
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

impl UserInputAddress {
    fn parse(raw: &str, url: &Url) -> Result<Self> {
        let segments = url.path_segments().context("expected a hierarchical URL")?;
        let [harness_name, session_id, "user_input", input_id] = segments.collect::<Vec<_>>()[..]
        else {
            bail!("expected consign://harness/<harness>/<session_id>/user_input/<id>");
        };
        ensure!(
            valid_component(session_id) && valid_component(input_id),
            "invalid session or input ID"
        );
        let address = Self {
            harness: harness_name.into(),
            session_id: session_id.into(),
            input_id: input_id.into(),
        };
        ensure!(
            raw == address.input_url(&address.input_id),
            "expected a canonical Consign input URL"
        );
        Ok(address)
    }

    fn input_url(&self, input_id: &str) -> String {
        format!(
            "consign://harness/{}/{}/user_input/{input_id}",
            self.harness, self.session_id
        )
    }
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

pub fn resolve(raw: &str, url: &Url, include_raw: bool) -> Result<ResolvedUserInput> {
    let address = UserInputAddress::parse(raw, url)?;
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

trait TranscriptAdapter {
    fn resolve(&self, address: &UserInputAddress, include_raw: bool) -> Result<ResolvedUserInput>;
}
