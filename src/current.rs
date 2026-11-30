use std::env;

use anyhow::{Context, Result, bail};

use crate::transcript::{self, ResolvedTranscript};

pub fn run(binding: Option<(String, String)>, recent: Option<u16>) -> Result<()> {
    let (harness, session_id) = match binding {
        Some(binding) => binding,
        None => detect_session()?,
    };
    let ResolvedTranscript::List { url, mut inputs } =
        transcript::session_inputs(&harness, &session_id)?
    else {
        bail!("expected a user input list");
    };
    if let Some(limit) = recent {
        inputs.drain(..inputs.len().saturating_sub(usize::from(limit)));
        return crate::print_json(&ResolvedTranscript::List { url, inputs });
    }

    let latest = inputs
        .last()
        .context("no persisted user input in this session")?;
    println!("{}", latest.url);
    Ok(())
}

fn detect_session() -> Result<(String, String)> {
    let mut bindings = [
        ("agy", "ANTIGRAVITY_CONVERSATION_ID"),
        ("claude-code", "CLAUDE_CODE_SESSION_ID"),
        ("codex", "CODEX_THREAD_ID"),
        ("dsh", "DSH_SESSION_ID"),
        ("opencode", "OPENCODE_SESSION_ID"),
        ("pi", "PI_SESSION_ID"),
    ]
    .into_iter()
    .filter_map(|(harness, variable)| {
        env::var(variable)
            .ok()
            .filter(|id| !id.is_empty())
            .map(|id| (harness, id))
    });
    let (harness, session_id) = bindings
        .next()
        .context("current session is unknown; pass --harness and --session-id")?;
    if bindings.next().is_some() {
        bail!("multiple harness session variables are present; pass --harness and --session-id");
    }
    Ok((harness.into(), session_id))
}
