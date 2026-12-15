//! Android permission and model-tool adapter; the Research module owns all public I/O.
use evohime_model_gateway::tools::{NativeToolCall, ToolSpec};
use serde_json::{json, Value};
pub(super) use evohime_research::public_network::{github_project, github_url, pinned_client, public_ipv4, short};

pub(super) fn is_network_tool(name: &str) -> bool {
    matches!(name, "web_search" | "web_open" | "github_search" | "github_read")
}

const TOOLS:[(&str,&str,&str);4]=[
    ("web_search","research.public_search","network.search"),
    ("web_open","research.public_open","network.fetch"),
    ("github_search","research.public_github_search","network.search"),
    ("github_read","research.public_github_read","network.fetch"),
];
pub(super) fn specs()->Vec<ToolSpec>{
    let Ok(registry)=super::linked_registry()else{return Vec::new();};
    TOOLS.iter().filter_map(|(name,capability,permission)|{
        let desc=registry.capability(capability)?;
        if desc.required_permissions.len()!=1||desc.required_permissions[0]!=*permission{return None;}
        Some(ToolSpec::function(*name,desc.description,desc.input_schema))
    }).collect()
}
pub(super) async fn execute(call:&NativeToolCall)->Result<String,&'static str>{
    if call.arguments.len()>4096{return Err("tool_input_too_large");}
    let input:Value=serde_json::from_str(&call.arguments).map_err(|_|"tool_invalid_json")?;
    if !input.is_object(){return Err("tool_invalid_json");}
    let (_,capability,permission)=TOOLS.iter().copied().find(|(name,_,_)|*name==call.name.as_str()).ok_or("tool_not_allowed")?;
    let registry=super::linked_registry().map_err(|_|"research_unavailable")?;
    let result=registry.invoke(
        uuid::Uuid::new_v4().to_string(),capability,input,None,
        |permissions|if permissions.len()==1&&permissions[0]==permission{Ok(())}else{Err("Research permission denied".into())},
    ).await.map_err(|error|match error.message.as_str(){
        "network_target_denied"=>"network_target_denied",
        "network_invalid_url"=>"network_invalid_url",
        "network_dns_failed"=>"network_dns_failed",
        "network_dns_timeout"=>"network_dns_timeout",
        "network_no_public_ipv4"=>"network_no_public_ipv4",
        "network_rate_limited"=>"network_rate_limited",
        "network_not_found"=>"network_not_found",
        "network_response_too_large"=>"network_response_too_large",
        "network_timeout"=>"network_timeout",
        "network_invalid_query"=>"network_invalid_query",
        "network_redirect_denied"=>"network_redirect_denied",
        "network_non_text_response"=>"network_non_text_response",
        "search_no_results_or_blocked"=>"search_no_results_or_blocked",
        "github_invalid_repository"=>"github_invalid_repository",
        "github_invalid_path"=>"github_invalid_path",
        "github_invalid_operation"=>"github_invalid_operation",
        "github_invalid_ref"=>"github_invalid_ref",
        _=>"research_unavailable",
    })?;
    serde_json::to_string(&json!({"ok":true,"output":result})).map_err(|_|"tool_encoding_failed")
}
