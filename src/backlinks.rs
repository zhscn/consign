use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use url::Url;

use crate::{resolve, state, transcript};

const PAGE_SIZE: usize = 50;

#[derive(Serialize)]
pub(crate) struct Backlinks<'a> {
    url: &'a str,
    sources: Vec<String>,
    next_after: Option<String>,
}

pub(crate) fn query<'a>(target: &'a str, after: Option<&str>) -> Result<Backlinks<'a>> {
    transcript::parse_input_link(target, &Url::parse(target)?, true)?;
    if let Some(after) = after {
        transcript::parse_input_link(after, &Url::parse(after)?, true)?;
    }
    let conn = state::open_local()?;
    let mut stmt = conn.prepare(
        "SELECT source_input_url FROM thread_mentions
         WHERE target_url = ?1 AND source_input_url > ?2
         ORDER BY source_input_url LIMIT ?3",
    )?;
    let mut sources = stmt
        .query_map(
            params![target, after.unwrap_or(""), PAGE_SIZE as i64 + 1],
            |row| row.get(0),
        )?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let next_after = if sources.len() > PAGE_SIZE {
        sources.truncate(PAGE_SIZE);
        sources.last().cloned()
    } else {
        None
    };
    Ok(Backlinks {
        url: target,
        sources,
        next_after,
    })
}

#[derive(Serialize)]
pub(crate) struct RefreshReport<'a> {
    url: &'a str,
    refreshed: Vec<String>,
    pub(crate) failed: Vec<RefreshFailure>,
}

#[derive(Serialize)]
pub(crate) struct RefreshFailure {
    url: String,
    error: String,
}

pub(crate) fn refresh(source: &str) -> Result<Option<RefreshReport<'_>>> {
    let url = Url::parse(source).context("invalid Consign URL")?;
    let Some(harness) = transcript::thread_list_harness(source, &url)? else {
        refresh_thread(source, &url)?;
        return Ok(None);
    };

    let mut report = RefreshReport {
        url: source,
        refreshed: Vec::new(),
        failed: Vec::new(),
    };
    for thread in resolve::discover_threads(harness)? {
        let source = thread.inputs_url;
        match Url::parse(&source)
            .map_err(anyhow::Error::from)
            .and_then(|url| refresh_thread(&source, &url))
        {
            Ok(()) => report.refreshed.push(source),
            Err(error) => report.failed.push(RefreshFailure {
                url: source,
                error: format!("{error:#}"),
            }),
        }
    }
    Ok(Some(report))
}

fn refresh_thread(source: &str, url: &Url) -> Result<()> {
    let address = transcript::parse_input_link(source, url, false)?;
    let (harness, session_id) = address.thread_key();
    let mut conn = state::open_local()?;
    conn.execute_batch(
        "PRAGMA temp_store = FILE;
         CREATE TEMP TABLE scanned_inputs (url TEXT PRIMARY KEY) WITHOUT ROWID;
         CREATE TEMP TABLE scanned_mentions (
             target_url TEXT NOT NULL, source_input_url TEXT NOT NULL,
             PRIMARY KEY (target_url, source_input_url)
         ) WITHOUT ROWID;",
    )?;
    for _ in 0..3 {
        let (revision, checkpoint): (i64, Option<String>) = conn
            .query_row(
                "SELECT revision, checkpoint FROM indexed_threads
                 WHERE harness = ?1 AND session_id = ?2",
                params![harness, session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, None));

        let checkpoint = {
            // Only the private staging tables are locked while reading the source.
            let staging = conn.transaction()?;
            staging.execute_batch("DELETE FROM scanned_inputs; DELETE FROM scanned_mentions;")?;
            let checkpoint = {
                let mut input = staging
                    .prepare("INSERT INTO scanned_inputs VALUES (?1) ON CONFLICT DO NOTHING")?;
                let mut mention = staging.prepare(
                    "INSERT INTO scanned_mentions VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                )?;
                transcript::scan_inputs(&address, checkpoint.as_deref(), |url, text| {
                    input.execute([&url])?;
                    for target in targets(text) {
                        mention.execute(params![target, url])?;
                    }
                    Ok(())
                })?
            };
            staging.commit()?;
            checkpoint
        };

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claimed = tx.execute(
            "INSERT INTO indexed_threads (harness, session_id, revision, checkpoint)
             SELECT ?1, ?2, 1, ?4
             WHERE ?3 = 0 OR EXISTS (
                 SELECT 1 FROM indexed_threads WHERE harness = ?1 AND session_id = ?2
             )
             ON CONFLICT (harness, session_id) DO UPDATE SET
                 revision = indexed_threads.revision + 1, checkpoint = excluded.checkpoint
             WHERE indexed_threads.revision = ?3",
            params![harness, session_id, revision, checkpoint],
        )?;
        if claimed == 0 {
            continue;
        }

        // A rescan may expose only the surviving history. Replace edges only
        // for inputs that were actually read again.
        tx.execute(
            "DELETE FROM thread_mentions
             WHERE source_harness = ?1 AND source_session_id = ?2
               AND source_input_url IN (SELECT url FROM scanned_inputs)",
            params![harness, session_id],
        )?;
        tx.execute(
            "INSERT INTO thread_mentions (target_url, source_input_url, source_harness, source_session_id)
             SELECT target_url, source_input_url, ?1, ?2 FROM scanned_mentions WHERE true
             ON CONFLICT (target_url, source_input_url) DO NOTHING",
            params![harness, session_id],
        )?;
        tx.commit().context("publish backlinks")?;
        return Ok(());
    }
    bail!("concurrent refresh of {source}; retry")
}

fn targets(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices("consign://").filter_map(|(start, _)| {
        if let Some(previous) = text[..start].chars().next_back() {
            ensure_boundary(previous)?;
        }
        let candidate = text[start..]
            .split(|ch: char| {
                ch.is_whitespace()
                    || matches!(
                        ch,
                        '<' | '>'
                            | '('
                            | ')'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | '"'
                            | '\''
                            | '`'
                            | ','
                            | ';'
                            | '，'
                            | '。'
                            | '；'
                            | '！'
                            | '？'
                            | '、'
                            | '）'
                            | '】'
                            | '」'
                            | '”'
                            | '》'
                    )
            })
            .next()?
            .trim_end_matches(['.', '!', ':']);
        let parsed = Url::parse(candidate).ok()?;
        transcript::parse_input_link(candidate, &parsed, true).ok()?;
        Some(candidate)
    })
}

fn ensure_boundary(previous: char) -> Option<()> {
    (!previous.is_ascii_alphanumeric() && !matches!(previous, '_' | '/' | '=' | '%' | '#'))
        .then_some(())
}
