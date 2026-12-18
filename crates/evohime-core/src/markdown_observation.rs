//! Configurable Markdown destinations for local observations.
use chrono::{Local, TimeZone};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    file: PathBuf,
    identity_column: String,
    primary_column: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Refresh {
    url: String,
    header: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    root: PathBuf,
    identity: String,
    current: PathBuf,
    history: PathBuf,
    identity_column: String,
    primary_column: String,
    primary_labels: String,
    value_labels: String,
    unit: String,
    secondary: Option<Table>,
    refresh: Option<Refresh>,
}

pub(crate) struct MarkdownProfile;

impl crate::local_observation::Profile for MarkdownProfile {
    fn validate(&self, value: &Value, _mode: &str, _process: &str) -> Result<(), String> {
        validate(value)
    }

    fn apply(
        &self,
        value: &Value,
        lines: &[String],
        time: u64,
        hash: &str,
    ) -> Result<bool, String> {
        apply(value, lines, time, hash)
    }

    fn refresh_endpoint(&self, value: &Value) -> Option<(String, String)> {
        let t = target(value).ok()?;
        let refresh = t.refresh?;
        let url = reqwest::Url::parse(&refresh.url).ok()?;
        if url.scheme() != "http"
            || url.host_str() != Some("127.0.0.1")
            || !refresh
                .header
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || refresh.header.is_empty()
            || refresh.header.len() > 80
        {
            return None;
        }
        Some((url.to_string(), refresh.header))
    }
}

fn target(value: &Value) -> Result<Target, String> {
    let t: Target = serde_json::from_value(value.clone()).map_err(|_| "invalid_target")?;
    if t.identity.trim().is_empty()
        || t.identity.len() > 120
        || t.identity.contains(['\n', '\r', '|'])
        || t.primary_labels.is_empty()
        || t.value_labels.is_empty()
        || t.primary_labels.len() > 120
        || t.value_labels.len() > 120
        || t.primary_labels.contains(['\n', '\r'])
        || t.value_labels.contains(['\n', '\r'])
        || !matches!(t.unit.as_str(), "" | "%")
    {
        return Err("invalid_target".into());
    }
    Ok(t)
}

fn read(root: &Path, relative: &Path) -> Result<String, String> {
    if relative.extension().and_then(|e| e.to_str()) != Some("md")
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')))
    {
        return Err("invalid_target".into());
    }
    let path = root.join(relative);
    if path.is_symlink()
        || !path
            .canonicalize()
            .map_err(|_| "panel_unavailable")?
            .starts_with(root.canonicalize().map_err(|_| "panel_unavailable")?)
    {
        return Err("panel_unavailable".into());
    }
    std::fs::read_to_string(path).map_err(|_| "panel_unavailable".into())
}

fn cells(line: &str) -> Vec<&str> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect()
}

fn column_level(text: &str, identity: &str, id_col: &str, value_col: &str) -> Option<u32> {
    let mut columns = None;
    let mut result = None;
    for line in text.lines() {
        if !line.starts_with('|') {
            columns = None;
            continue;
        }
        let c = cells(line);
        if let (Some(i), Some(v)) = (
            c.iter().position(|x| *x == id_col),
            c.iter().position(|x| *x == value_col),
        ) {
            columns = Some((i, v));
            continue;
        }
        if let Some((i, v)) = columns {
            if c.get(i) == Some(&identity) {
                if result.is_some() {
                    return None;
                }
                result = c.get(v)?.parse().ok();
            }
        }
    }
    result
}

fn replace_level(text: &str, identity: &str, id_col: &str, value_col: &str, level: u32) -> String {
    let mut columns = None;
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if !line.starts_with('|') {
            columns = None;
            out.push_str(line);
            continue;
        }
        let c = cells(line);
        if let (Some(i), Some(v)) = (
            c.iter().position(|x| *x == id_col),
            c.iter().position(|x| *x == value_col),
        ) {
            columns = Some((i, v));
        } else if let Some((i, v)) = columns {
            if c.get(i) == Some(&identity) {
                let mut parts: Vec<_> = line.split('|').map(str::to_owned).collect();
                if let Some(part) = parts.get_mut(v + 1) {
                    *part = format!(" {level} ");
                }
                out.push_str(&parts.join("|"));
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

fn validate(value: &Value) -> Result<(), String> {
    let t = target(value)?;
    let current = read(&t.root, &t.current)?;
    read(&t.root, &t.history)?;
    column_level(&current, &t.identity, &t.identity_column, &t.primary_column)
        .ok_or("identity_not_unique")?;
    if let Some(s) = &t.secondary {
        read(&t.root, &s.file)?;
    }
    Ok(())
}

fn contains_identity(text: &str, identity: &str) -> bool {
    text.match_indices(identity).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + identity.len()..].chars().next();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

fn number_at_start(text: &str, unit: &str) -> Option<f64> {
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '(');
    let number: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .collect();
    if number.is_empty()
        || (!unit.is_empty() && !text[number.len()..].trim_start().starts_with(unit))
    {
        return None;
    }
    let n: f64 = number.replace(',', ".").parse().ok()?;
    (n.is_finite() && n >= 0.0 && (unit != "%" || n < 100.0)).then_some(n)
}

fn parse(lines: &[String], t: &Target) -> Option<(u32, f64)> {
    if !lines
        .iter()
        .any(|line| contains_identity(line, &t.identity))
    {
        return None;
    }
    let mut primary = Vec::new();
    let mut values = Vec::new();
    for line in lines {
        let lower = line.to_lowercase();
        let mut primary_line = false;
        for label in t.primary_labels.split('|').filter(|s| !s.is_empty()) {
            let label = label.to_lowercase();
            if let Some((before, after)) = lower.split_once(&label) {
                let after =
                    after.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '.');
                let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
                let n = digits
                    .parse::<u32>()
                    .ok()
                    .or_else(|| before.split_whitespace().last()?.parse().ok());
                if let Some(n) = n {
                    primary.push(n);
                    primary_line = true;
                }
            }
        }
        if primary_line {
            if let Some(n) = lower
                .split_once('(')
                .and_then(|(_, rest)| number_at_start(rest, &t.unit))
            {
                values.push(n);
            }
        }
        for label in t.value_labels.split('|').filter(|s| !s.is_empty()) {
            if let Some((_, rest)) = lower.split_once(&label.to_lowercase()) {
                if let Some(n) = number_at_start(rest, &t.unit) {
                    values.push(n);
                }
            }
        }
    }
    primary.sort_unstable();
    primary.dedup();
    values.sort_by(f64::total_cmp);
    values.dedup();
    match (primary.as_slice(), values.as_slice()) {
        ([p], [v]) if *p > 0 => Some((*p, *v)),
        _ => None,
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("evohime-tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| "panel_write_failed")?;
    use std::io::Write;
    let result = f.write_all(text.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    if result.is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err("panel_write_failed".into());
    }
    Ok(())
}

fn apply(value: &Value, lines: &[String], time: u64, hash: &str) -> Result<bool, String> {
    let t = target(value)?;
    let Some((primary, number)) = parse(lines, &t) else {
        return Ok(false);
    };
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let current = read(&t.root, &t.current)?;
    let history = read(&t.root, &t.history)?;
    let Some(previous) = column_level(&current, &t.identity, &t.identity_column, &t.primary_column)
    else {
        return Ok(false);
    };
    if primary < previous {
        return Ok(false);
    }
    // Reject frames containing another identity from the same table.
    let mut columns = None;
    for line in current.lines() {
        if !line.starts_with('|') {
            columns = None;
            continue;
        }
        let c = cells(line);
        if let (Some(i), Some(v)) = (
            c.iter().position(|x| *x == t.identity_column),
            c.iter().position(|x| *x == t.primary_column),
        ) {
            columns = Some((i, v));
            continue;
        }
        if let Some((i, v)) = columns {
            if let (Some(other), Some(n)) = (c.get(i), c.get(v)) {
                if n.parse::<u32>().is_ok()
                    && *other != t.identity
                    && lines.iter().any(|l| contains_identity(l, other))
                {
                    return Ok(false);
                }
            }
        }
    }
    let marker = format!("<!-- local-observation:{hash} ");
    if current.contains(&marker) {
        return Ok(false);
    }
    for block in current.split("\n## ").skip(1) {
        if !block
            .lines()
            .next()
            .is_some_and(|h| h.starts_with(&format!("{} —", t.identity)))
        {
            continue;
        }
        if let Some((_, tail)) = block.split_once("<!-- local-observation:") {
            let fields: Vec<_> = tail.split_whitespace().collect();
            if let [_, ts, p, n, ..] = fields.as_slice() {
                if let (Ok(ts), Ok(p), Ok(n)) =
                    (ts.parse::<u64>(), p.parse::<u32>(), n.parse::<f64>())
                {
                    if time <= ts || primary < p || (primary == p && number < n) {
                        return Ok(false);
                    }
                }
            }
        }
    }
    let date = Local
        .timestamp_millis_opt(i64::try_from(time).map_err(|_| "invalid_time")?)
        .single()
        .ok_or("invalid_time")?
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let formatted = number.to_string();
    let tag = format!("<!-- local-observation:{hash} {time} {primary} {formatted} -->");
    let entry = format!(
        "\n\n## {} — {date}\n- {} {primary}. {} {}{}.\n{tag}\n",
        t.identity,
        t.primary_labels.split('|').next().unwrap_or_default(),
        t.value_labels.split('|').next().unwrap_or_default(),
        formatted.replace('.', ","),
        t.unit
    );
    let mut next = replace_level(
        &current,
        &t.identity,
        &t.identity_column,
        &t.primary_column,
        primary,
    );
    next.push_str(&entry);
    if read(&t.root, &t.current)? != current || read(&t.root, &t.history)? != history {
        return Err("panel_changed".into());
    }
    if let Some(s) = &t.secondary {
        let old = read(&t.root, &s.file)?;
        let updated = replace_level(
            &old,
            &t.identity,
            &s.identity_column,
            &s.primary_column,
            primary,
        );
        if old != updated {
            write_atomic(&t.root.join(&s.file), &updated)?;
        }
    }
    if !history.contains(&marker) {
        write_atomic(&t.root.join(&t.history), &format!("{history}{entry}"))?;
    }
    write_atomic(&t.root.join(&t.current), &next)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn structured_observations_update_current_and_history() {
        let root = std::env::temp_dir().join(format!(
            "evohime-observation-fixture-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("current.md"),
            "| Name | Level |\n|---|---|\n| Hero | 60 |\n| Other | 60 |\n",
        )
        .unwrap();
        std::fs::write(
            root.join("secondary.md"),
            "| Name | Level |\n|---|---|\n| Hero | 60 |\n",
        )
        .unwrap();
        std::fs::write(root.join("history.md"), "# History\n").unwrap();
        let target = serde_json::json!({
            "root":root,"identity":"Hero","current":"current.md","history":"history.md",
            "identity_column":"Name","primary_column":"Level","primary_labels":"Level|Lv.",
            "value_labels":"Experience|Exp","unit":"%",
            "secondary":{"file":"secondary.md","identity_column":"Name","primary_column":"Level"}
        });
        let frame = lines(&["Hero", "Level 61", "Experience 0,447%"]);
        let hash = "a".repeat(64);
        assert!(apply(&target, &frame, 1_800_000_000_000, &hash).unwrap());
        let current = std::fs::read_to_string(root.join("current.md")).unwrap();
        let history = std::fs::read_to_string(root.join("history.md")).unwrap();
        assert_eq!(column_level(&current, "Hero", "Name", "Level"), Some(61));
        assert!(current.contains("Experience 0,447%"));
        assert!(history.contains("Experience 0,447%"));
        assert!(std::fs::read_to_string(root.join("secondary.md"))
            .unwrap()
            .contains("| Hero | 61 |"));
        assert!(!apply(&target, &frame, 1_800_000_000_001, &hash).unwrap());
        assert!(!apply(&target, &frame, 1_799_999_999_999, &"b".repeat(64)).unwrap());
        assert!(!apply(
            &target,
            &lines(&["Other", "Level 62", "Experience 1%"]),
            1_800_000_000_002,
            &"c".repeat(64)
        )
        .unwrap());
        assert!(!apply(
            &target,
            &lines(&["Hero", "Other", "Level 62", "Experience 1%"]),
            1_800_000_000_002,
            &"d".repeat(64)
        )
        .unwrap());
        assert!(!apply(
            &target,
            &lines(&["Hero", "Level 62", "Experience ?%"]),
            1_800_000_000_002,
            &"e".repeat(64)
        )
        .unwrap());
        assert_eq!(
            history,
            std::fs::read_to_string(root.join("history.md")).unwrap()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
