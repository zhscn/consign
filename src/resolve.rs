use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

use crate::{state, transcript};

#[derive(Serialize)]
#[serde(untagged)]
pub enum ResolvedLink {
    Transcript(transcript::ResolvedTranscript),
}

pub fn resolve(raw: &str, include_raw: bool) -> Result<ResolvedLink> {
    let url = Url::parse(raw).context("invalid Consign URL")?;
    ensure!(url.scheme() == "consign", "expected a consign:// URL");
    let namespace = url.host_str().context("missing Consign URL namespace")?;

    match namespace {
        "harness" => {
            let result = if let Some(harness) = transcript::thread_list_harness(raw, &url)? {
                ensure!(!include_raw, "--raw requires a single user input URL");
                transcript::ResolvedTranscript::Threads {
                    url: raw.into(),
                    threads: discover_threads(harness)?,
                }
            } else {
                transcript::resolve(raw, &url, include_raw)?
            };
            Ok(ResolvedLink::Transcript(result))
        }
        _ => bail!("unsupported Consign URL namespace: {namespace}"),
    }
}

pub(crate) fn discover_threads(harness: &str) -> Result<Vec<transcript::ThreadSummary>> {
    let observed_at = SystemTime::now();
    let threads = transcript::recent_threads(harness)?;
    if !threads.is_empty() {
        let observed_at_ms = i64::try_from(observed_at.duration_since(UNIX_EPOCH)?.as_millis())?;
        state::record_native_threads(&mut state::open_local()?, harness, &threads, observed_at_ms)
            .with_context(|| format!("record discovered {harness} threads"))?;
    }
    Ok(threads)
}
