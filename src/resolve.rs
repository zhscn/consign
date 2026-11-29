use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use url::Url;

use crate::transcript;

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
        "harness" => transcript::resolve(raw, &url, include_raw).map(ResolvedLink::Transcript),
        _ => bail!("unsupported Consign URL namespace: {namespace}"),
    }
}
