use evohime_model_gateway::NativeToolCall;
use std::borrow::Cow;

/// Имена инструментов, которые допускаются в legacy-тексте ответа модели.
pub const LEGACY_TOOL_NAMES: &[&str] = &[
    "run_agent",
    "glob",
    "list_dir",
    "read",
    "grep",
    "write",
    "edit",
    "bash",
    "git_status",
    "git_diff",
    "git_commit",
    "git_pull",
    "git_push",
    "git_log",
    "git_show",
    "git_blame",
    "git_list_changed_files",
    "mcp_call",
    "memory_search",
    "browser_open_page",
    "browser_extract",
    "browser_session_navigate",
    "browser_session_read",
    "browser_session_click",
    "browser_session_screenshot",
    "browser_session_type",
    "browser_session_close",
    "web_fetch",
];

/// Принимает и канонический id, и историческую форму с точками.
///
/// Модель могла напечатать вызов по старой памяти, а сохранённый ответ —
/// хранить точечное имя. Разделитель нормализуется до проверки по списку,
/// поэтому legacy-вызов не теряется и не расширяет набор инструментов.
fn canonical_tool_name(name: &str) -> Option<&'static str> {
    if let Some(canonical) = LEGACY_TOOL_NAMES
        .iter()
        .find(|candidate| **candidate == name)
    {
        return Some(*canonical);
    }
    let rewritten = name.replace('.', "_");
    LEGACY_TOOL_NAMES
        .iter()
        .find(|candidate| **candidate == rewritten)
        .copied()
}

fn is_supported_tool_name(name: &str) -> bool {
    canonical_tool_name(name).is_some()
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn attribute_value(tag: &str, attribute: &str) -> Option<String> {
    let marker = format!("{attribute}=\"");
    let start = tag.find(&marker)? + marker.len();
    let end = tag[start..].find('\"')? + start;
    Some(xml_unescape(&tag[start..end]))
}

/// Markers that begin a tool call a model printed as text instead of using the
/// provider's tool-call field.
/// Маркеры, которыми legacy-модель обозначает текстовый вызов инструмента.
/// Ordered markers that identify legacy text-encoded tool calls.
const TOOL_CALL_MARKERS: [&str; 6] = [
    "<function_calls>",
    "<invoke",
    "<tool_call>",
    "<tool_use>",
    "```json",
    "```tool",
];

/// The part of a model reply a person should read.
///
/// Models without native tool calling print the call itself into the message,
/// so the prose ends where the first call begins. Sending the raw content to
/// the shell would put XML in the middle of the conversation.
///
/// ```
/// use evohime_model_adapters::legacy_parser::visible_agent_text;
///
/// assert_eq!(
///     visible_agent_text("I'll inspect this. <function_calls>…"),
///     "I'll inspect this."
/// );
/// ```
pub fn visible_agent_text<'a>(content: &'a str) -> Cow<'a, str> {
    let cut = TOOL_CALL_MARKERS
        .iter()
        .filter_map(|marker| content.find(marker))
        .min()
        .unwrap_or(content.len());
    Cow::Borrowed(content[..cut].trim())
}

/// Parses XML `<function_calls>` / `<invoke>` blocks embedded in model text.
pub fn parse_legacy_function_calls(content: &str, iteration: usize) -> Vec<NativeToolCall> {
    let mut calls = Vec::new();
    let mut json_cursor = 0;
    while let Some(relative_start) = content[json_cursor..].find("<function_calls>") {
        let start = json_cursor + relative_start + "<function_calls>".len();
        let Some(relative_end) = content[start..].find("</function_calls>") else {
            break;
        };
        let end = start + relative_end;
        let body = content[start..end].trim();
        if let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(body) {
            for item in items {
                let Some(name) = item
                    .get("tool_name")
                    .or_else(|| item.get("name"))
                    .and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                if let Some(canonical) = canonical_tool_name(name) {
                    let arguments = item
                        .get("arguments")
                        .or_else(|| item.get("parameters"))
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({}));
                    calls.push(NativeToolCall {
                        id: format!("legacy-json-{iteration}-{}", calls.len()),
                        name: canonical.to_string(),
                        arguments: arguments.to_string(),
                    });
                }
            }
        }
        json_cursor = end + "</function_calls>".len();
    }

    let mut cursor = 0;
    while let Some(relative_start) = content[cursor..].find("<invoke") {
        let start = cursor + relative_start;
        let Some(tag_end_relative) = content[start..].find('>') else {
            break;
        };
        let tag_end = start + tag_end_relative;
        let Some(name) = attribute_value(&content[start..=tag_end], "name") else {
            cursor = tag_end + 1;
            continue;
        };
        let supported = canonical_tool_name(&name);
        let body_start = tag_end + 1;
        let Some(body_end_relative) = content[body_start..].find("</invoke>") else {
            break;
        };
        let body_end = body_start + body_end_relative;
        let body = &content[body_start..body_end];
        let mut arguments = serde_json::Map::new();
        let mut parameter_cursor = 0;
        while let Some(relative_parameter) = body[parameter_cursor..].find("<parameter") {
            let parameter_start = parameter_cursor + relative_parameter;
            let Some(parameter_tag_end_relative) = body[parameter_start..].find('>') else {
                break;
            };
            let parameter_tag_end = parameter_start + parameter_tag_end_relative;
            let tag = &body[parameter_start..=parameter_tag_end];
            let Some(parameter_name) = attribute_value(tag, "name") else {
                parameter_cursor = parameter_tag_end + 1;
                continue;
            };
            let value_start = parameter_tag_end + 1;
            let Some(value_end_relative) = body[value_start..].find("</parameter>") else {
                break;
            };
            let value_end = value_start + value_end_relative;
            arguments.insert(
                parameter_name,
                serde_json::Value::String(xml_unescape(body[value_start..value_end].trim())),
            );
            parameter_cursor = value_end + "</parameter>".len();
        }
        if let Some(canonical) = supported {
            calls.push(NativeToolCall {
                id: format!("legacy-{iteration}-{}", calls.len()),
                name: canonical.to_string(),
                arguments: serde_json::Value::Object(arguments).to_string(),
            });
        }
        cursor = body_end + "</invoke>".len();
    }
    calls
}

/// Parses an explicit filesystem action, never incidental tool names in a report.
pub fn parse_natural_tool_intent(content: &str, iteration: usize) -> Option<NativeToolCall> {
    let (name, arguments) = if let Some((prefix, block)) = content.split_once("```json") {
        let (body, tail) = block.split_once("```")?;
        if !tail.trim().is_empty() || prefix.contains("```") {
            return None;
        }
        let mut value = serde_json::from_str::<serde_json::Value>(body.trim()).ok()?;
        let object = value.as_object_mut()?;
        let action = natural_action(prefix);
        let name = match object.remove("tool") {
            Some(tool) => {
                let name = canonical_tool_name(tool.as_str()?)?;
                if action.is_some_and(|(explicit, _)| explicit != name) {
                    return None;
                }
                name
            }
            None => action?.0,
        };
        let arguments = match object.remove("arguments") {
            Some(args) if object.is_empty() && args.is_object() => args,
            Some(_) => return None,
            None => value,
        };
        match name {
            "read" | "list_dir" => {
                let path = arguments.get("path")?.as_str()?;
                if path.trim().is_empty() || (name == "read" && path == ".") {
                    return None;
                }
            }
            "glob" if arguments.get("pattern").is_some() => {}
            "grep"
                if ["query", "pattern", "text"]
                    .iter()
                    .any(|key| arguments.get(*key).is_some()) => {}
            _ => return None,
        }
        (name, arguments)
    } else {
        let (name, rest) = natural_action(content)?;
        let (connector, quoted) = rest.split_once('`')?;
        let (argument, tail) = quoted.split_once('`')?;
        if !matches!(tail.trim(), "" | "." | "!")
            || argument.trim().is_empty()
            || argument.contains(['\n', '\r'])
        {
            return None;
        }
        match (name, connector.trim()) {
            ("grep", "" | "для поиска") => {
                ("grep", serde_json::json!({"query": argument}))
            }
            ("read", "" | "для файла")
            | ("list_dir" | "glob", "" | "для папки" | "для каталога") => {
                if canonical_tool_name(argument).is_some()
                    || argument.contains(['{', '}', '[', ']'])
                    || (name == "read" && argument == ".")
                {
                    return None;
                }
                let tool = if name == "glob" { "list_dir" } else { name };
                (tool, serde_json::json!({"path": argument}))
            }
            _ => return None,
        }
    };
    Some(NativeToolCall {
        id: format!("natural-{iteration}"),
        name: name.to_owned(),
        arguments: arguments.to_string(),
    })
}

// Bind the argument to the verb and tool in the same final sentence.
fn natural_action(content: &str) -> Option<(&'static str, &str)> {
    let line = content.trim().lines().next_back()?.trim();
    let sentence = line.rsplit(". ").next()?.trim();
    let (verb, rest) = sentence.split_once(char::is_whitespace)?;
    if !matches!(
        verb.to_lowercase().as_str(),
        "вызываю" | "вызову" | "вызвать" | "запрашиваю"
    ) {
        return None;
    }
    let rest = rest.trim_start();
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let token = rest[..end].trim_end_matches(':');
    let name = token
        .strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .unwrap_or(token);
    Some((canonical_tool_name(name)?, rest[end..].trim()))
}

/// Parses `<tool_call>` or `<tool_code>` tagged tool invocations.
pub fn parse_tagged_tool_call(content: &str, iteration: usize) -> Option<NativeToolCall> {
    if let Some(start) = content.find("<tool_code>") {
        let body_start = start + "<tool_code>".len();
        let body_end = content[body_start..].find("</tool_code>")? + body_start;
        let wrapped = format!(
            "<tool_call>{}</tool_call>",
            content[body_start..body_end].trim()
        );
        return parse_tagged_tool_call(&wrapped, iteration);
    }
    if let (Some(name_start), Some(input_start)) =
        (content.find("<tool_name>"), content.find("<tool_input>"))
    {
        let name_start = name_start + "<tool_name>".len();
        let name_end = content[name_start..].find("</tool_name>")? + name_start;
        let input_start = input_start + "<tool_input>".len();
        let input_end = content[input_start..].find("</tool_input>")? + input_start;
        let name = content[name_start..name_end].trim();
        if !is_supported_tool_name(name) {
            return None;
        }
        let arguments =
            serde_json::from_str::<serde_json::Value>(content[input_start..input_end].trim())
                .ok()?;
        return Some(NativeToolCall {
            id: format!("tagged-{iteration}"),
            name: name.to_string(),
            arguments: arguments.to_string(),
        });
    }
    let start_marker = "<tool_call>";
    let end_marker = "</tool_call>";
    let start = content.find(start_marker)? + start_marker.len();
    let end = content[start..].find(end_marker)? + start;
    let body = content[start..end].trim();
    let (name, arguments) = if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let name = value.get("name")?.as_str()?.to_string();
        let arguments = value
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        (name, arguments)
    } else {
        let open = body.find('(')?;
        let name = body[..open].trim().to_string();
        let params = body[open + 1..].strip_suffix(')')?.trim();
        let mut arguments = serde_json::Map::new();
        for pair in params.split(',').filter(|pair| !pair.trim().is_empty()) {
            let (key, value) = pair.split_once('=')?;
            let value = value.trim().trim_matches('"').trim_matches('\'');
            arguments.insert(
                key.trim().to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        (name, serde_json::Value::Object(arguments))
    };
    if !matches!(
        name.as_str(),
        "glob" | "list_dir" | "read" | "grep" | "git_status" | "git_diff"
    ) {
        return None;
    }
    Some(NativeToolCall {
        id: format!("tagged-{iteration}"),
        name,
        arguments: arguments.to_string(),
    })
}

/// Parses plain-text `tool_name` + `key: value` lines from legacy model replies.
pub fn parse_plain_tool_call(content: &str, iteration: usize) -> Option<NativeToolCall> {
    // Строка целиком — имя инструмента. Принимается и каноническая форма, и
    // историческая с точками: модель могла напечатать старое имя по памяти.
    let name = content
        .lines()
        .find_map(|line| canonical_tool_name(line.trim()))?;
    let argument_keys = [
        "path",
        "query",
        "remote",
        "branch",
        "reference",
        "force",
        "command",
        "prompt",
        "model_route",
        "url",
        "method",
        "selector",
        "attribute",
        "text",
        "params",
        "max_steps",
        "timeout_ms",
        "max_chars",
        "limit",
        "max_count",
        "start_line",
        "end_line",
        "settle_ms",
        "full_page",
    ];
    let mut parsed_arguments = serde_json::Map::new();
    for (key, value) in content
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim(), value.trim()))
        .filter(|(key, _)| argument_keys.contains(key))
    {
        let json_value = match key {
            "force" | "full_page" => match value.parse::<bool>() {
                Ok(parsed) => serde_json::Value::Bool(parsed),
                Err(error) => {
                    tracing::debug!(argument = key, %error, "legacy boolean argument kept as text");
                    serde_json::Value::String(value.to_string())
                }
            },
            "max_steps" | "timeout_ms" | "max_chars" | "limit" | "settle_ms" => {
                match value.parse::<u64>() {
                    Ok(number) => serde_json::Value::Number(number.into()),
                    Err(error) => {
                        tracing::debug!(argument = key, %error, "legacy numeric argument kept as text");
                        serde_json::Value::String(value.to_string())
                    }
                }
            }
            "params" => match serde_json::from_str(value) {
                Ok(parsed) => parsed,
                Err(error) => {
                    tracing::debug!(argument = key, %error, "legacy params kept as text");
                    serde_json::Value::String(value.to_string())
                }
            },
            _ => serde_json::Value::String(value.trim_matches(['"', '\'']).to_string()),
        };
        parsed_arguments.insert(key.to_string(), json_value);
    }
    if parsed_arguments.is_empty()
        && evohime_tool_runtime::tool_namespace(name) != "git"
        && !matches!(name, "browser_session_read" | "browser_session_close")
    {
        return None;
    }
    let arguments = serde_json::Value::Object(parsed_arguments).to_string();
    Some(NativeToolCall {
        id: format!("plain-{iteration}"),
        name: name.to_string(),
        arguments,
    })
}

/// Parses XML tags named directly after a known legacy tool (`<tool_name>...</tool_name>`).
pub fn parse_xml_named_tool_call(content: &str, iteration: usize) -> Option<NativeToolCall> {
    let name = LEGACY_TOOL_NAMES
        .iter()
        .find(|candidate| content.contains(&format!("<{}>", candidate)))
        .copied()?;
    let start_marker = format!("<{}>", name);
    let end_marker = format!("</{}>", name);
    let start = content.find(&start_marker)? + start_marker.len();
    let end = content[start..].find(&end_marker)? + start;
    let body = &content[start..end];
    if body.trim().is_empty() && matches!(name, "browser_session_read" | "browser_session_close") {
        return Some(NativeToolCall {
            id: format!("xml-{iteration}"),
            name: name.to_string(),
            arguments: "{}".to_string(),
        });
    }
    let parameter_start = body.find("<parameter")?;
    let tag_end = body[parameter_start..].find('>')? + parameter_start;
    let value_end = body[tag_end + 1..].find("</parameter>")? + tag_end + 1;
    let tag = &body[parameter_start..=tag_end];
    let parameter_name = attribute_value(tag, "name").or_else(|| {
        body[tag_end + 1..value_end]
            .split_once('>')
            .map(|(key, _)| key.trim().to_string())
    })?;
    let value = if tag.contains("name=") {
        body[tag_end + 1..value_end].trim().to_string()
    } else {
        body[tag_end + 1..value_end]
            .split_once('>')
            .map(|(_, value)| value.trim().to_string())?
    };
    Some(NativeToolCall {
        id: format!("xml-{iteration}"),
        name: name.to_string(),
        arguments: serde_json::json!({ parameter_name: value }).to_string(),
    })
}

/// Removes `<function_calls>...</function_calls>` blocks from model text.
pub fn strip_legacy_function_blocks(content: &str) -> String {
    let mut cleaned = String::with_capacity(content.len());
    let mut cursor = 0;
    while let Some(relative_start) = content[cursor..].find("<function_calls>") {
        let start = cursor + relative_start;
        cleaned.push_str(&content[cursor..start]);
        let block_start = start + "<function_calls>".len();
        let Some(relative_end) = content[block_start..].find("</function_calls>") else {
            break;
        };
        cursor = block_start + relative_end + "</function_calls>".len();
    }
    cleaned.push_str(&content[cursor..]);
    cleaned.trim().to_string()
}

#[cfg(test)]
mod natural_intent_tests {
    use super::parse_natural_tool_intent;

    #[test]
    fn binds_only_the_explicit_argument() {
        let call = parse_natural_tool_intent(
            "Проверил `git_diff`. Вызываю `read` для файла `src/lib.rs`.",
            1,
        )
        .expect("read");
        assert_eq!(call.name, "read");
        assert_eq!(call.arguments, r#"{"path":"src/lib.rs"}"#);
        for report in [
            "`aab55ac` исследован. Вызову list_dir позже.",
            "Нельзя вызвать read `git_status`.",
            "Вызываю read `git_diff`",
            "Вызываю read `[InlineData(null)]`",
            "Вызываю list_dir `list_dir {\"path\":\"aab55ac\"}`",
            "Вызываю list_dir для папки `src` и `docs`",
            "Вызываю read_many `foo`",
            "Проверка read\n```json\n{\"path\":\"file\"}\n```",
            "Вызываю read\n```json\n{\"tool\":\"list_dir\",\"path\":\".\"}\n```",
        ] {
            assert!(parse_natural_tool_intent(report, 0).is_none(), "{report}");
        }
    }

    #[test]
    fn fenced_arguments_use_the_named_tool_without_inventing_a_path() {
        let call = parse_natural_tool_intent(
            "Ранее read.\n```json\n{\"tool\":\"grep\",\"arguments\":{\"query\":\"read\"}}\n```",
            1,
        )
        .expect("grep");
        assert_eq!(call.name, "grep");
        assert_eq!(call.arguments, r#"{"query":"read"}"#);
        assert!(parse_natural_tool_intent("Вызываю read\n```json\n{}\n```", 2).is_none());
    }
}
