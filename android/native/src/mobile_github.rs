//! Scoped user-token GitHub adapter. Model calls can read and propose; only
//! the explicit Android review action can publish a commit.
use super::mobile_network as net;
use evohime_model_gateway::tools::{NativeToolCall, ToolSpec};
use futures_util::StreamExt;
use reqwest::{Method, Url};
use serde_json::{json, Value};
use std::net::IpAddr;

const API: &str = "https://api.github.com/";
const LIMIT: usize = 4*1024*1024;
const MAX_FILES: usize = 5;
const MAX_CONTENT: usize = 48*1024;
const MAX_PLAN_CONTENT: usize = 96*1024;
const MAX_PATCH_EDITS: usize = 20;
const MAX_RANGE_CHARS: usize = 4000;

pub(super) struct Account {
    token: String,
    pub(super) repository: String,
    pub(super) branch: String,
    login: String,
    id: u64,
}

fn sha(s: &str) -> bool { s.len()==40 && s.bytes().all(|b| b.is_ascii_hexdigit()) }
fn segment(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len()<=max && !matches!(s,"."|"..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'))
}
fn target(repository: &str, branch: &str) -> Result<(), &'static str> {
    let (owner,repo)=repository.split_once('/').ok_or("github_invalid_repository")?;
    if !segment(owner,39)||!segment(repo,100)||branch.len()>150||branch.contains("..")
        || branch.split('/').any(|s| !segment(s,100)||s.starts_with('.')||s.ends_with('.')||s.ends_with(".lock")) {
        return Err("github_invalid_scope");
    }
    Ok(())
}
fn next_page(page:u64,count:usize)->u64{
    if page<10000&&count==100{page+1}else{0}
}
fn token_valid(token: &str) -> bool {
    token.len()>=20 && token.len()<=512 && token.bytes().all(|b| b.is_ascii_alphanumeric()||b==b'_')
        && (token.starts_with("github_pat_")||token.starts_with("ghp_")||token.starts_with("gho_")||token.starts_with("ghu_"))
}
fn string<'a>(v:&'a Value,k:&str)->Result<&'a str,&'static str>{
    v.get(k).and_then(Value::as_str).ok_or("github_invalid_input")
}
impl Account {
    pub(super) fn parse(token:String, scope:&str)->Result<Self,String>{
        let v:Value=serde_json::from_str(scope).map_err(|_| "github_invalid_scope")?;
        let repository=v["repository"].as_str().unwrap_or("").to_owned();
        let branch=v["branch"].as_str().unwrap_or("").to_owned();
        let login=string(&v,"login")?.to_owned();
        let id=v["id"].as_u64().ok_or("github_invalid_account")?;
        if !repository.is_empty(){target(&repository,&branch)?;}else if !branch.is_empty(){return Err("github_invalid_scope".into());}
        if !token_valid(&token)||!segment(&login,39)||id==0{return Err("github_invalid_account".into());}
        Ok(Self{token,repository,branch,login,id})
    }
    fn with_target(&self, repository:&str, branch:&str)->Result<Self,&'static str>{
        target(repository,branch)?;
        Ok(Self{token:self.token.clone(),repository:repository.to_owned(),branch:branch.to_owned(),login:self.login.clone(),id:self.id})
    }
}
async fn select_target(account:&Account,input:&Value)->Result<Account,&'static str>{
    let repo=input["repository"].as_str().unwrap_or(&account.repository);
    if repo.is_empty(){return Err("github_repository_required");}
    let branch=input["branch"].as_str().filter(|s|!s.is_empty());
    if let Some(branch)=branch{return account.with_target(repo,branch);}
    if repo==account.repository&&!account.branch.is_empty(){return account.with_target(repo,&account.branch);}
    let provisional=account.with_target(repo,"main")?;
    let info=get(&provisional,repo_route(&provisional,&[])?).await?;
    account.with_target(repo,string(&info,"default_branch")?)
}
fn route(parts:&[&str])->Result<Url,&'static str>{
    let mut url=Url::parse(API).map_err(|_| "github_invalid_url")?;
    {let mut p=url.path_segments_mut().map_err(|_| "github_invalid_url")?;p.pop_if_empty().extend(parts.iter().copied());}
    Ok(url)
}
fn repo_route(account:&Account, suffix:&[&str])->Result<Url,&'static str>{
    let (owner,repo)=account.repository.split_once('/').ok_or("github_invalid_repository")?;
    let mut parts=vec!["repos",owner,repo];parts.extend_from_slice(suffix);route(&parts)
}
async fn request(token:&str, method:Method, url:Url, body:Option<Value>, raw:bool)->Result<String,&'static str>{
    if url.host_str()!=Some("api.github.com")||!token_valid(token){return Err("github_invalid_account");}
    let client=net::pinned_client(&url).await?;
    let mut req=client.request(method,url).bearer_auth(token)
        .header("Accept",if raw {"application/vnd.github.raw+json"}else{"application/vnd.github+json"})
        .header("X-GitHub-Api-Version","2022-11-28");
    if let Some(value)=body{req=req.json(&value);}
    let res=req.send().await.map_err(|_| "github_network_error")?;
    if !res.remote_addr().is_some_and(|a|matches!(a.ip(),IpAddr::V4(ip) if net::public_ipv4(ip))){return Err("github_peer_denied");}
    match res.status().as_u16(){
        200..=299=>{},401=>return Err("github_auth_failed"),403=>return Err("github_permission_or_rate_limit"),
        404=>return Err("github_not_found"),409|422=>return Err("github_conflict_or_validation"),429=>return Err("github_rate_limit"),
        _=>return Err("github_http_error")
    }
    if res.content_length().is_some_and(|n|n>LIMIT as u64){return Err("github_response_too_large");}
    let mut bytes=Vec::new();let mut stream=res.bytes_stream();
    while let Some(chunk)=stream.next().await{
        let chunk=chunk.map_err(|_|"github_network_error")?;
        if bytes.len().saturating_add(chunk.len())>LIMIT{return Err("github_response_too_large");}
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_|"github_non_text")
}
async fn get(account:&Account,url:Url)->Result<Value,&'static str>{
    let text=request(&account.token,Method::GET,url,None,false).await?;
    serde_json::from_str(&text).map_err(|_|"github_invalid_response")
}
async fn mutate(account:&Account,method:Method,url:Url,body:Value)->Result<Value,&'static str>{
    let text=request(&account.token,method,url,Some(body),false).await?;
    serde_json::from_str(&text).map_err(|_|"github_invalid_response")
}
async fn identity(token:&str)->Result<Value,&'static str>{
    let text=request(token,Method::GET,route(&["user"])?,None,false).await?;
    let v:Value=serde_json::from_str(&text).map_err(|_|"github_invalid_response")?;
    if !segment(string(&v,"login")?,39)||v["id"].as_u64().unwrap_or(0)==0{return Err("github_invalid_account");}
    Ok(v)
}
async fn head(account:&Account)->Result<String,&'static str>{
    let mut parts=vec!["git","ref","heads"];parts.extend(account.branch.split('/'));
    let v=get(account,repo_route(account,&parts)?).await?;
    let value=string(&v["object"],"sha")?;
    if !sha(value)||v["ref"]!=format!("refs/heads/{}",account.branch){return Err("github_invalid_response");}
    Ok(value.to_owned())
}
pub(super) async fn verify(token:String,scope:&str)->Result<String,String>{
    let v:Value=serde_json::from_str(scope).map_err(|_|"github_invalid_scope")?;
    let repository=string(&v,"repository")?.to_owned();let branch=string(&v,"branch")?.to_owned();
    target(&repository,&branch)?;
    let user=identity(&token).await?;
    let cfg=json!({"repository":repository,"branch":branch,"login":user["login"],"id":user["id"]});
    let account=Account::parse(token,&cfg.to_string())?;
    let _=head(&account).await?;
    Ok(cfg.to_string())
}
pub(super) async fn account_identity(token:&str)->Result<String,String>{
    let user=identity(token).await?;
    Ok(json!({"login":user["login"],"id":user["id"]}).to_string())
}
pub(super) async fn repositories(token:&str,page:u64)->Result<String,String>{
    if !(1..=10000).contains(&page){return Err("github_invalid_page".into());}
    let mut url=route(&["user","repos"])?;
    url.query_pairs_mut().append_pair("per_page","100").append_pair("sort","full_name").append_pair("direction","asc").append_pair("page",&page.to_string());
    let text=request(token,Method::GET,url,None,false).await?;
    let value:Value=serde_json::from_str(&text).map_err(|_|"github_invalid_response")?;
    let rows=value.as_array().ok_or("github_invalid_response")?;
    let repos:Vec<Value>=rows.iter().take(100).filter_map(|row|{
        let name=row["full_name"].as_str()?;let branch=row["default_branch"].as_str()?;
        if target(name,branch).is_err(){return None;}
        Some(json!({"repository":name,"branch":branch,"private":row["private"].as_bool(),"archived":row["archived"].as_bool()}))
    }).collect();
    Ok(json!({"repositories":repos,"next_page":next_page(page,rows.len())}).to_string())
}
fn project_branches(repository:&str,rows:&[Value])->Vec<Value>{
    rows.iter().take(100).filter_map(|row|{
        let branch=row["name"].as_str()?;
        let commit=row["commit"]["sha"].as_str()?;
        if target(repository,branch).is_err()||!sha(commit){return None;}
        Some(json!({"branch":branch,"sha":commit,"protected":row["protected"].as_bool()}))
    }).collect()
}
pub(super) async fn branches(account:&Account,repository:&str,page:u64)->Result<String,String>{
    if !(1..=10000).contains(&page){return Err("github_invalid_page".into());}
    let selected=account.with_target(repository,"main")?;
    let info=get(&selected,repo_route(&selected,&[])?).await?;
    let default=string(&info,"default_branch")?;
    target(repository,default)?;
    let mut url=repo_route(&selected,&["branches"])?;
    url.query_pairs_mut().append_pair("per_page","100").append_pair("page",&page.to_string());
    let data=get(&selected,url).await?;
    let rows=data.as_array().ok_or("github_invalid_response")?;
    Ok(json!({"repository":repository,"default_branch":default,"branches":project_branches(repository,rows),"next_page":next_page(page,rows.len())}).to_string())
}
pub(super) async fn create_repository(account:&Account,raw:&str)->Result<String,String>{
    let input:Value=serde_json::from_str(raw).map_err(|_|"github_invalid_input")?;
    let name=string(&input,"name")?;
    if !segment(name,100){return Err("github_invalid_repository".into());}
    let private=input["private"].as_bool().ok_or("github_invalid_input")?;
    let user=identity(&account.token).await?;
    if user["id"]!=account.id||user["login"]!=account.login{return Err("github_account_changed".into());}
    let created=mutate(account,Method::POST,route(&["user","repos"])?,json!({"name":name,"private":private,"auto_init":true})).await?;
    let repo=string(&created,"full_name")?;let branch=string(&created,"default_branch")?;
    let selected=account.with_target(repo,branch)?;
    if created["owner"]["id"]!=account.id||created["private"]!=private{return Err("github_create_unconfirmed".into());}
    let _=head(&selected).await?;
    Ok(json!({"repository":repo,"branch":branch}).to_string())
}
pub(super) fn is_tool(name:&str)->bool{matches!(name,"github_account_read"|"github_propose_commit"|"github_list_repositories"|"github_list_branches"|"github_inspect"|"github_find_files"|"github_search_file"|"github_read_file_range"|"github_propose_patch"|"gh_cli"|"git_cli")}
pub(super) fn specs()->Vec<ToolSpec>{
    vec![
        ToolSpec::function("github_list_repositories","List repositories accessible to the signed-in user; use next_page for additional results.",json!({"type":"object","properties":{"page":{"type":"integer","minimum":1}},"additionalProperties":false})),
        ToolSpec::function("github_list_branches","List accessible branches and their HEADs for a repository. Use next_page for additional results.",json!({"type":"object","properties":{"repository":{"type":"string"},"page":{"type":"integer","minimum":1}},"additionalProperties":false})),
        ToolSpec::function("github_inspect","Read issue or pull request details, paginated discussions and file changes, or commit details/files. Select repository explicitly or use project default. For issue/pull supply number; for commit supply full SHA. Results are bounded; follow next_page and patch_truncated markers. Read-only.",json!({"type":"object","properties":{"repository":{"type":"string"},"operation":{"type":"string","enum":["issue","issue_comments","pull","pull_comments","pull_reviews","pull_files","commit","commit_files"]},"number":{"type":"integer","minimum":1},"sha":{"type":"string"},"page":{"type":"integer","minimum":1}},"required":["operation"],"additionalProperties":false})),
        ToolSpec::function("gh_cli","Scoped GitHub CLI-style operations: auth status, repo view, issue list, pr list. No shell or arbitrary API calls.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"command":{"type":"string","enum":["auth status","repo view","issue list","pr list"]}},"required":["command"],"additionalProperties":false})),
        ToolSpec::function("git_cli","Remote Git CLI-style operations: ls-remote, log, show (path), ls-tree (optional path). For commit/push use github_propose_commit, then user review.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"command":{"type":"string","enum":["ls-remote","log","show","ls-tree"]},"path":{"type":"string"}},"required":["command"],"additionalProperties":false})),
        ToolSpec::function("github_account_read","Read an accessible repository. Specify owner/repo, or omit to use the project default. Omit branch to use its default. Use repo to obtain base_sha.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"operation":{"type":"string","enum":["repo","directory","file","commits","issues","pulls"]},"path":{"type":"string"}},"required":["operation"],"additionalProperties":false})),
        ToolSpec::function("github_find_files","Find paths in the complete Git tree at the current branch HEAD. Filter by directory prefix, case-insensitive path substring and kind (file/directory/all). Returns up to 20 sorted entries with modes, SHA and size when available. Not a content search. Continue with next_offset, identical filters and base_sha. Fails if the tree is incomplete.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"prefix":{"type":"string"},"query":{"type":"string"},"kind":{"type":"string","enum":["all","file","directory"]},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0}},"additionalProperties":false})),
        ToolSpec::function("github_search_file","Find literal text within one existing UTF-8 file (up to 96 KiB). Returns numbered matching lines, up to 10 per page, with bounded snippets. Use next_offset (zero-based line index), same query and base_sha to continue. Case-sensitive by default; not a regex or repository-wide content search.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"path":{"type":"string"},"query":{"type":"string","minLength":1,"maxLength":256},"case_sensitive":{"type":"boolean"},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0}},"required":["path","query"],"additionalProperties":false})),
        ToolSpec::function("github_read_file_range","Read an exact UTF-8 character range from a file at the current branch HEAD. Offset is zero-based Unicode character index, not bytes. Continue at next_offset, passing returned base_sha to detect changes. A nonzero offset requires base_sha. Max 4000 characters per call. File must be at most 96 KiB.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"path":{"type":"string"},"base_sha":{"type":"string"},"offset":{"type":"integer","minimum":0},"length":{"type":"integer","minimum":1,"maximum":4000}},"required":["path"],"additionalProperties":false})),
        ToolSpec::function("github_propose_patch","Prepare a review-only commit by replacing exact unique text fragments in existing UTF-8 files, preserving all other text. Read the original first and use its base_sha. Every old fragment must be nonempty, occur exactly once in the original, and not overlap another edit. Empty new text deletes the fragment. All edits refer to the original, not earlier replacements. Never publishes.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"base_sha":{"type":"string"},"message":{"type":"string"},"files":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"object","properties":{"path":{"type":"string"},"edits":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","properties":{"old":{"type":"string"},"new":{"type":"string"}},"required":["old","new"],"additionalProperties":false}}},"required":["path","edits"],"additionalProperties":false}}},"required":["base_sha","message","files"],"additionalProperties":false})),
        ToolSpec::function("github_propose_commit","Prepare a review-only commit of up to five complete UTF-8 files. Never publishes. Use base_sha from github_account_read. For deletion set delete=true instead of content.",json!({"type":"object","properties":{"repository":{"type":"string"},"branch":{"type":"string"},"base_sha":{"type":"string"},"message":{"type":"string"},"files":{"type":"array","maxItems":5,"items":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"delete":{"type":"boolean"}},"required":["path"],"additionalProperties":false}}},"required":["base_sha","message","files"],"additionalProperties":false})),
    ]
}
const INSPECT_PAGE_SIZE:usize=5;
fn inspect_route(account:&Account,input:&Value)->Result<Url,&'static str>{
    let op=string(input,"operation")?;
    let page=input.get("page").map(|v|v.as_u64().ok_or("github_invalid_page")).transpose()?.unwrap_or(1);
    if !(1..=1000).contains(&page){return Err("github_invalid_page");}
    let mut url=match op{
        "issue"|"issue_comments"|"pull"|"pull_comments"|"pull_reviews"|"pull_files"=>{
            let number=input["number"].as_u64().filter(|n|*n>0).ok_or("github_invalid_number")?.to_string();
            let parts=match op{
                "issue"=>vec!["issues",number.as_str()],
                "issue_comments"=>vec!["issues",number.as_str(),"comments"],
                "pull"=>vec!["pulls",number.as_str()],
                // Pull request conversation comments are issue comments; reviews are separate.
                "pull_comments"=>vec!["issues",number.as_str(),"comments"],
                "pull_reviews"=>vec!["pulls",number.as_str(),"reviews"],
                "pull_files"=>vec!["pulls",number.as_str(),"files"],
                _=>return Err("github_invalid_operation"),
            };
            repo_route(account,&parts)?
        },
        "commit"|"commit_files"=>{
            let commit=string(input,"sha")?;
            if !sha(commit){return Err("github_invalid_ref");}
            repo_route(account,&["commits",commit])?
        },
        _=>return Err("github_invalid_operation"),
    };
    if matches!(op,"issue_comments"|"pull_comments"|"pull_reviews"|"pull_files"|"commit_files"){
        url.query_pairs_mut().append_pair("per_page",&INSPECT_PAGE_SIZE.to_string()).append_pair("page",&page.to_string());
    }else if op=="commit"{
        url.query_pairs_mut().append_pair("per_page","1");
    }
    Ok(url)
}
fn bounded(value:&Value,key:&str,max:usize)->Value{
    value[key].as_str().map(|s|json!(net::short(s,max))).unwrap_or(Value::Null)
}
fn text_truncated(value:&Value,key:&str,max:usize)->bool{
    value[key].as_str().is_some_and(|s|s.chars().count()>max)
}
fn inspect_file(v:&Value)->Value{
    json!({"filename":bounded(v,"filename",512),"previous_filename":bounded(v,"previous_filename",512),
        "status":bounded(v,"status",32),"additions":v["additions"].as_u64(),"deletions":v["deletions"].as_u64(),
        "patch":bounded(v,"patch",2500),"patch_truncated":text_truncated(v,"patch",2500),
        "patch_available":v["patch"].is_string()})
}
fn inspect_projection(value:&Value,input:&Value)->Result<Value,&'static str>{
    let op=string(input,"operation")?;
    let page=input["page"].as_u64().unwrap_or(1);
    match op{
        "issue"|"pull"=>{
            if value["number"].as_u64()!=input["number"].as_u64()||value["number"].as_u64().is_none(){
                return Err("github_invalid_response");
            }
            // The issues endpoint also exposes pull requests, so don't mislabel them.
            if op=="issue"&&value.get("pull_request").is_some(){return Err("github_use_pull");}
            let mut out=json!({"number":value["number"],"title":bounded(value,"title",300),"state":bounded(value,"state",32),
                "body":bounded(value,"body",6000),"body_truncated":text_truncated(value,"body",6000),
                "author":bounded(&value["user"],"login",100),"url":bounded(value,"html_url",2048),
                "updated_at":bounded(value,"updated_at",64),"comments":value["comments"].as_u64()});
            if op=="pull"{
                out["head"]=bounded(&value["head"],"ref",150);out["base"]=bounded(&value["base"],"ref",150);
                out["head_sha"]=bounded(&value["head"],"sha",40);out["base_sha"]=bounded(&value["base"],"sha",40);
                out["draft"]=json!(value["draft"].as_bool());out["merged"]=json!(value["merged"].as_bool());
                out["changed_files"]=json!(value["changed_files"].as_u64());
                out["additions"]=json!(value["additions"].as_u64());out["deletions"]=json!(value["deletions"].as_u64());
            }
            Ok(out)
        },
        "commit"=>{
            if value["sha"].as_str()!=input["sha"].as_str()||value["sha"].as_str().is_none(){return Err("github_invalid_response");}
            Ok(json!({"sha":value["sha"],"message":bounded(&value["commit"],"message",4000),
                "message_truncated":text_truncated(&value["commit"],"message",4000),"author":bounded(&value["commit"]["author"],"name",160),
                "date":bounded(&value["commit"]["committer"],"date",64),"url":bounded(value,"html_url",2048),
                "additions":value["stats"]["additions"].as_u64(),"deletions":value["stats"]["deletions"].as_u64()}))
        },
        "issue_comments"|"pull_comments"|"pull_reviews"|"pull_files"|"commit_files"=>{
            if op=="commit_files"&&value["sha"].as_str()!=input["sha"].as_str(){return Err("github_invalid_response");}
            let rows=if op=="commit_files"{value["files"].as_array()}else{value.as_array()}.ok_or("github_invalid_response")?;
            let items:Vec<Value>=rows.iter().take(INSPECT_PAGE_SIZE).map(|v|{
                if matches!(op,"pull_files"|"commit_files"){inspect_file(v)}else{
                    json!({"author":bounded(&v["user"],"login",100),"body":bounded(v,"body",2500),
                        "body_truncated":text_truncated(v,"body",2500),"state":bounded(v,"state",32),
                        "created_at":bounded(v,"created_at",64),"submitted_at":bounded(v,"submitted_at",64),
                        "url":bounded(v,"html_url",2048)})
                }
            }).collect();
            // The API may cap file pagination; a full page is not proof more data exists.
            Ok(json!({"items":items,"page":page,"next_page":if rows.len()>=INSPECT_PAGE_SIZE&&page<1000{page+1}else{0},
                "page_limit":1000,"page_size":INSPECT_PAGE_SIZE}))
        },
        _=>Err("github_invalid_operation")
    }
}
async fn inspect(account:&Account,input:&Value)->Result<Value,&'static str>{
    let repository=input["repository"].as_str().unwrap_or(&account.repository);
    if repository.is_empty(){return Err("github_repository_required");}
    // Repository-wide endpoints must not require a live project branch.
    let selected=account.with_target(repository,"main")?;
    let url=inspect_route(&selected,input)?;
    let source=url.as_str().to_owned();
    let value=get(&selected,url).await?;
    let mut output=inspect_projection(&value,input)?;
    output["repository"]=json!(repository);output["source"]=json!(source);
    Ok(output)
}
fn valid_path(path:&str)->bool{
    !path.is_empty()&&path.len()<=512&&path.split('/').all(|s|!s.is_empty()&&!matches!(s,"."|".."|".git")&&!s.contains(['\\','\0','%'])&&!s.chars().any(char::is_control))
}
fn normalize_plan(input:&Value)->Result<Value,&'static str>{
    let base=string(input,"base_sha")?;
    let message=string(input,"message")?;
    if !sha(base)||message.trim().is_empty()||message.len()>500||message.chars().any(|c|c.is_control()&&c!='\n'){return Err("github_invalid_plan");}
    let files=input["files"].as_array().ok_or("github_invalid_plan")?;
    if files.is_empty()||files.len()>MAX_FILES{return Err("github_invalid_plan");}
    let mut total=0usize;let mut rows=Vec::new();let mut seen=std::collections::HashSet::new();
    for file in files{
        let path=string(file,"path")?;
        if !valid_path(path)||!seen.insert(path){return Err("github_invalid_path");}
        if file.get("delete").is_some_and(|v|!v.is_boolean()){return Err("github_invalid_plan");}
        let delete=file["delete"].as_bool().unwrap_or(false);
        if delete{
            if file.get("content").is_some(){return Err("github_invalid_plan");}
            rows.push(json!({"path":path,"delete":true}));
        }else{
            let content=string(file,"content")?;
            total=total.saturating_add(content.len());
            if total>MAX_PLAN_CONTENT||content.contains('\0'){return Err("github_plan_too_large");}
            rows.push(json!({"path":path,"content":content,"delete":false}));
        }
    }
    // Reject overlapping file and directory replacements.
    for a in &seen{for b in &seen{if a!=b&&b.starts_with(&format!("{a}/")){return Err("github_invalid_path");}}}
    Ok(json!({"base_sha":base,"message":message,"files":rows}))
}
async fn read(account:&Account,input:&Value)->Result<Value,&'static str>{
    let operation=string(input,"operation")?;
    let base=head(account).await?;
    let args=json!({"repository":account.repository,"operation":operation,"path":input.get("path").and_then(Value::as_str).unwrap_or(""),"ref":base});
    let (url,op)=net::github_url(&args)?;
    let source=url.as_str().to_owned();
    let raw=op=="file";
    let text=request(&account.token,Method::GET,url,None,raw).await?;
    let mut output=if raw{
        if text.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return Err("github_non_text");}
        let truncated=text.chars().count()>8000;
        json!({"text":net::short(&text,8000),"truncated":truncated})
    }else{
        let value:Value=serde_json::from_str(&text).map_err(|_|"github_invalid_response")?;
        net::github_project(&value,op)?
    };
    output["base_sha"]=json!(base);output["source"]=json!(source);output["repository"]=json!(account.repository);output["branch"]=json!(account.branch);Ok(output)
}
fn cli_operation(tool:&str,command:&str)->Option<&'static str>{
    match (tool,command){
        ("gh_cli","repo view")=>Some("repo"),("gh_cli","issue list")=>Some("issues"),("gh_cli","pr list")=>Some("pulls"),
        ("git_cli","log")=>Some("commits"),("git_cli","show")=>Some("file"),("git_cli","ls-tree")=>Some("directory"),
        _=>None,
    }
}
async fn cli(account:&Account,tool:&str,input:&Value)->Result<Value,&'static str>{
    let command=string(input,"command")?;
    if tool=="gh_cli"&&command=="auth status"{
        let user=identity(&account.token).await?;
        if user["id"]!=account.id{return Err("github_account_changed");}
        return Ok(json!({"authenticated":true,"login":account.login,"repository":account.repository}));
    }
    if tool=="git_cli"&&command=="ls-remote"{
        return Ok(json!({"ref":format!("refs/heads/{}",account.branch),"sha":head(account).await?}));
    }
    let op=cli_operation(tool,command).ok_or("github_cli_command_denied")?;
    read(account,&json!({"operation":op,"path":input["path"].as_str().unwrap_or("")})).await
}
pub(super) async fn execute(account:&Account,call:&NativeToolCall,proposal:&mut Option<Value>)->Result<String,&'static str>{
    if call.arguments.len()>MAX_CONTENT+8192{return Err("github_plan_too_large");}
    let input:Value=serde_json::from_str(&call.arguments).map_err(|_|"github_invalid_input")?;
    if !input.is_object(){return Err("github_invalid_input");}
    let output=match call.name.as_str(){
        "github_list_repositories"=>serde_json::from_str(&repositories(&account.token,input["page"].as_u64().unwrap_or(1)).await.map_err(|_|"github_list_failed")?).map_err(|_|"github_invalid_response")?,
        "github_list_branches"=>serde_json::from_str(&branches(account,input["repository"].as_str().unwrap_or(&account.repository),input["page"].as_u64().unwrap_or(1)).await.map_err(|_|"github_branch_list_failed")?).map_err(|_|"github_invalid_response")?,
        "github_inspect"=>inspect(account,&input).await?,
        "github_find_files"=>find_files(&select_target(account,&input).await?,&input).await?,
        "github_search_file"=>search_file(&select_target(account,&input).await?,&input).await?,
        "github_read_file_range"=>read_range(&select_target(account,&input).await?,&input).await?,
        "github_propose_patch"=>{
            if proposal.is_some(){return Err("github_one_proposal_per_turn");}
            let selected=select_write_target(account,&input)?;
            let plan=patch_plan(&selected,&input).await?;
            let count=plan["files"].as_array().map(Vec::len).unwrap_or(0);
            *proposal=Some(tag_plan(&selected,plan));
            json!({"status":"awaiting_user_review","files":count})
        },
        "github_account_read"=>read(&select_target(account,&input).await?,&input).await?,
        "gh_cli" if input["command"]=="auth status"=>cli(account,&call.name,&input).await?,
        "gh_cli"|"git_cli"=>cli(&select_target(account,&input).await?,&call.name,&input).await?,
        "github_propose_commit"=>{
            if proposal.is_some(){return Err("github_one_proposal_per_turn");}
            let selected=select_write_target(account,&input)?;
            let account=&selected;
            let plan=normalize_plan(&input)?;
            if head(account).await?!=string(&plan,"base_sha")?{return Err("github_head_changed");}
            let result=json!({"status":"awaiting_user_review","files":plan["files"].as_array().map(Vec::len).unwrap_or(0)});
            *proposal=Some(tag_plan(account,plan));result
        },
        _=>return Err("tool_not_allowed")
    };
    Ok(json!({"ok":true,"output":output}).to_string())
}

fn tag_plan(account:&Account,mut plan:Value)->Value{
    plan["repository"]=json!(account.repository);plan["branch"]=json!(account.branch);
    plan["login"]=json!(account.login);plan["account_id"]=json!(account.id);
    plan
}
fn select_write_target(account:&Account,input:&Value)->Result<Account,&'static str>{
    if account.repository.is_empty()||account.branch.is_empty(){return Err("github_project_binding_required");}
    let repository=input["repository"].as_str().unwrap_or(&account.repository);
    let branch=input["branch"].as_str().unwrap_or(&account.branch);
    if !repository.eq_ignore_ascii_case(&account.repository)||branch!=account.branch{
        return Err("github_project_target_mismatch");
    }
    account.with_target(&account.repository,&account.branch)
}
fn approved_target(account:&Account,raw:&str)->Result<(Account,Value),String>{
    if raw.len()>MAX_PLAN_CONTENT*6+16384{return Err("github_plan_too_large".into());}
    let value:Value=serde_json::from_str(raw).map_err(|_|"github_invalid_plan")?;
    if value["login"]!=account.login||value["account_id"]!=account.id{return Err("github_scope_changed".into());}
    string(&value,"repository")?;string(&value,"branch")?;
    let selected=select_write_target(account,&value)?;
    Ok((selected,normalize_plan(&value)?))
}
async fn checked_tree(account:&Account,plan:&Value)->Result<(String,Vec<Value>),&'static str>{
    let user=identity(&account.token).await?;
    if user["id"]!=account.id||user["login"]!=account.login{return Err("github_account_changed".into());}
    let base=string(plan,"base_sha")?;
    if head(account).await?!=base{return Err("github_head_changed".into());}
    let commit=get(account,repo_route(account,&["git","commits",base])?).await?;
    let base_tree=string(&commit["tree"],"sha")?.to_owned();
    if !sha(&base_tree){return Err("github_invalid_response".into());}
    let mut url=repo_route(account,&["git","trees",&base_tree])?;url.query_pairs_mut().append_pair("recursive","1");
    let existing=get(account,url).await?;
    if existing["truncated"]!=false{return Err("github_tree_truncated".into());}
    let old=existing["tree"].as_array().ok_or("github_invalid_response")?.clone();
    Ok((base_tree,old))
}
fn previous_file<'a>(old:&'a [Value],path:&str)->Result<Option<&'a Value>,&'static str>{
    if old.iter().any(|e|e["path"].as_str().is_some_and(|p|path.starts_with(&format!("{p}/")))&&e["type"]!="tree"){
        return Err("github_path_conflict");
    }
    let previous=old.iter().find(|e|e["path"]==path);
    if let Some(entry)=previous{
        if entry["type"]!="blob"||!matches!(string(entry,"mode")?,"100644"|"100755")||!sha(string(entry,"sha")?){
            return Err("github_unsupported_file_type");
        }
    }
    Ok(previous)
}
const MAX_REVIEW_OLD:usize=96*1024;
const MAX_REVIEW_LINES:usize=12000;
const MAX_DIFF_CELLS:usize=250000;
fn diff_lines(before:&str,after:&str)->Result<Value,&'static str>{
    let a:Vec<&str>=before.split_inclusive('\n').collect();
    let b:Vec<&str>=after.split_inclusive('\n').collect();
    if a.len().saturating_add(b.len())>MAX_REVIEW_LINES{return Err("github_review_too_large");}
    let prefix=a.iter().zip(&b).take_while(|(x,y)|x==y).count();
    let suffix=a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x,y)|x==y).count();
    let left=&a[prefix..a.len()-suffix];let right=&b[prefix..b.len()-suffix];
    let (n,m)=(left.len(),right.len());
    let coarse=(n+1).saturating_mul(m+1)>MAX_DIFF_CELLS;
    let mut rows=Vec::new();
    let mut additions=0usize;let mut deletions=0usize;
    // Show exact changed lines, including line terminators, and original/new line numbers.
    // Common prefix and suffix are omitted; unchanged interior lines locate the edits.
    if coarse{
        for (i,line) in left.iter().enumerate(){rows.push(json!({"kind":"-","old":prefix+i+1,"text":line}));deletions+=1;}
        for (j,line) in right.iter().enumerate(){rows.push(json!({"kind":"+","new":prefix+j+1,"text":line}));additions+=1;}
    }else{
        let width=m+1;let mut lcs=vec![0u32;(n+1)*width];
        for i in (0..n).rev(){for j in (0..m).rev(){
            lcs[i*width+j]=if left[i]==right[j]{1+lcs[(i+1)*width+j+1]}else{lcs[(i+1)*width+j].max(lcs[i*width+j+1])};
        }}
        let (mut i,mut j)=(0,0);
        while i<n||j<m{
            if i<n&&j<m&&left[i]==right[j]{i+=1;j+=1;}
            else if i<n&&(j==m||lcs[(i+1)*width+j]>=lcs[i*width+j+1]){
                rows.push(json!({"kind":"-","old":prefix+i+1,"text":left[i]}));i+=1;deletions+=1;
            }else{
                rows.push(json!({"kind":"+","new":prefix+j+1,"text":right[j]}));j+=1;additions+=1;
            }
        }
    }
    Ok(json!({"lines":rows,"additions":additions,"deletions":deletions,"coarse":coarse}))
}
async fn original_text(account:&Account,base:&str,path:&str)->Result<String,&'static str>{
    let input=json!({"repository":account.repository,"operation":"file","path":path,"ref":base});
    let (url,_)=net::github_url(&input)?;
    let value=request(&account.token,Method::GET,url,None,true).await?;
    if value.len()>MAX_REVIEW_OLD{return Err("github_review_too_large".into());}
    if value.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')){return Err("github_non_text".into());}
    Ok(value)
}
fn optional_uint(input:&Value,key:&str,default:u64)->Result<u64,&'static str>{
    input.get(key).map(|v|v.as_u64().ok_or("github_invalid_range")).transpose().map(|v|v.unwrap_or(default))
}
fn validate_pinned_base(input:&Value,base:&str,offset:usize)->Result<(),&'static str>{
    match input.get("base_sha"){
        Some(v)=>{
            let expected=v.as_str().filter(|s|sha(s)).ok_or("github_invalid_ref")?;
            if expected!=base{return Err("github_head_changed");}
        },
        None if offset>0=>return Err("github_base_required"),
        None=>{},
    }
    Ok(())
}
const TREE_PAGE_SIZE:usize=20;
fn tree_page(tree:&[Value],input:&Value,offset:usize)->Result<Value,&'static str>{
    let prefix=input.get("prefix").map(|v|v.as_str().ok_or("github_invalid_path")).transpose()?.unwrap_or("");
    if !prefix.is_empty()&&!valid_path(prefix){return Err("github_invalid_path");}
    let query=input.get("query").map(|v|v.as_str().ok_or("github_invalid_query")).transpose()?.unwrap_or("");
    if query.len()>256||query.chars().any(char::is_control){return Err("github_invalid_query");}
    let query=query.to_lowercase();
    let filter=input.get("kind").map(|v|v.as_str().ok_or("github_invalid_kind")).transpose()?.unwrap_or("all");
    if !matches!(filter,"all"|"file"|"directory"){return Err("github_invalid_kind");}
    let descendant=format!("{prefix}/");
    let mut matched=Vec::new();let mut skipped=0usize;
    for entry in tree{
        let Some(path)=entry["path"].as_str().filter(|p|valid_path(p)) else{skipped+=1;continue};
        let Some(mode)=entry["mode"].as_str() else{skipped+=1;continue};
        let Some(oid)=entry["sha"].as_str().filter(|v|sha(v)) else{skipped+=1;continue};
        let kind=match (entry["type"].as_str(),mode){
            (Some("tree"),"040000")=>"directory",
            (Some("blob"),"100644"|"100755")=>"file",
            (Some("blob"),"120000")=>"symlink",
            (Some("commit"),"160000")=>"submodule",
            _=>{skipped+=1;continue},
        };
        if !prefix.is_empty()&&path!=prefix&&!path.starts_with(descendant.as_str()){continue;}
        if !query.is_empty()&&!path.to_lowercase().contains(query.as_str()){continue;}
        if filter!="all"&&filter!=kind{continue;}
        matched.push((path,kind,mode,oid,entry["size"].as_u64()));
    }
    matched.sort_unstable_by(|a,b|a.0.cmp(b.0));
    if offset>matched.len(){return Err("github_invalid_range");}
    let end=offset.saturating_add(TREE_PAGE_SIZE).min(matched.len());
    let items:Vec<Value>=matched[offset..end].iter().map(|(path,kind,mode,oid,size)|json!({
        "path":path,"kind":kind,"mode":mode,"sha":oid,"size":size
    })).collect();
    Ok(json!({"items":items,"total":matched.len(),"offset":offset,
        "next_offset":if end<matched.len(){Some(end)}else{None},
        "skipped_unsupported":skipped,"prefix":prefix,"query":input["query"].as_str().unwrap_or(""),"kind":filter}))
}
async fn find_files(account:&Account,input:&Value)->Result<Value,&'static str>{
    let offset=usize::try_from(optional_uint(input,"offset",0)?).map_err(|_|"github_invalid_range")?;
    let base=head(account).await?;
    validate_pinned_base(input,&base,offset)?;
    let (_,tree)=checked_tree(account,&json!({"base_sha":base})).await?;
    let mut output=tree_page(&tree,input,offset)?;
    output["base_sha"]=json!(base);output["repository"]=json!(account.repository);output["branch"]=json!(account.branch);
    Ok(output)
}
const SEARCH_PAGE_SIZE:usize=10;
const SEARCH_SNIPPET_CHARS:usize=600;
fn file_search_options(input:&Value)->Result<(&str,bool),&'static str>{
    let query=string(input,"query")?;
    if query.is_empty()||query.chars().count()>256||query.chars().any(char::is_control){return Err("github_invalid_query");}
    let sensitive=input.get("case_sensitive").map(|v|v.as_bool().ok_or("github_invalid_query")).transpose()?.unwrap_or(true);
    Ok((query,sensitive))
}
fn search_file_page(text:&str,query:&str,sensitive:bool,offset:usize)->Result<Value,&'static str>{
    let lines:Vec<&str>=text.lines().collect();
    if offset>lines.len(){return Err("github_invalid_range");}
    let needle=if sensitive{query.to_owned()}else{query.to_lowercase()};
    let mut items=Vec::new();let mut next=None;
    for (index,line) in lines.iter().enumerate().skip(offset){
        let matches=if sensitive{line.contains(&needle)}else{line.to_lowercase().contains(&needle)};
        if !matches{continue;}
        if items.len()==SEARCH_PAGE_SIZE{next=Some(index);break;}
        // Preserve original text and do not claim a bounded snippet contains the whole match.
        let count=line.chars().count();
        let start=if sensitive{
            line.find(&needle).map(|byte|line[..byte].chars().count().saturating_sub(100)).unwrap_or(0)
        }else{0};
        let snippet:String=line.chars().skip(start).take(SEARCH_SNIPPET_CHARS).collect();
        let truncated=start>0||start+snippet.chars().count()<count;
        items.push(json!({"line":index+1,"text":snippet,"snippet_offset":start,
            "truncated":truncated,"match_visible":if sensitive{snippet.contains(&needle)}else{snippet.to_lowercase().contains(&needle)}}));
    }
    Ok(json!({"items":items,"offset":offset,"next_offset":next,"total_lines":lines.len(),
        "query":query,"case_sensitive":sensitive}))
}
async fn search_file(account:&Account,input:&Value)->Result<Value,&'static str>{
    let path=string(input,"path")?;
    if !valid_path(path){return Err("github_invalid_path");}
    let (query,sensitive)=file_search_options(input)?;
    let offset=usize::try_from(optional_uint(input,"offset",0)?).map_err(|_|"github_invalid_range")?;
    let base=head(account).await?;
    validate_pinned_base(input,&base,offset)?;
    let (_,tree)=checked_tree(account,&json!({"base_sha":base})).await?;
    if previous_file(&tree,path)?.is_none(){return Err("github_file_missing");}
    let content=original_text(account,&base,path).await?;
    let mut output=search_file_page(&content,query,sensitive,offset)?;
    output["base_sha"]=json!(base);output["repository"]=json!(account.repository);
    output["branch"]=json!(account.branch);output["path"]=json!(path);
    Ok(output)
}
fn text_range(text:&str,offset:usize,length:usize)->Result<Value,&'static str>{
    if !(1..=MAX_RANGE_CHARS).contains(&length){return Err("github_invalid_range");}
    let total=text.chars().count();
    if offset>total{return Err("github_invalid_range");}
    let start_line=text.chars().take(offset).filter(|c|*c=='\n').count()+1;
    let chunk:String=text.chars().skip(offset).take(length).collect();
    let end=offset+chunk.chars().count();
    Ok(json!({"text":chunk,"offset":offset,"end_offset":end,"total_chars":total,
        "start_line":start_line,"next_offset":if end<total{Some(end)}else{None},
        "truncated":end<total}))
}
async fn read_range(account:&Account,input:&Value)->Result<Value,&'static str>{
    let path=string(input,"path")?;
    if !valid_path(path){return Err("github_invalid_path");}
    let offset=usize::try_from(optional_uint(input,"offset",0)?).map_err(|_|"github_invalid_range")?;
    let length=usize::try_from(optional_uint(input,"length",MAX_RANGE_CHARS as u64)?).map_err(|_|"github_invalid_range")?;
    if !(1..=MAX_RANGE_CHARS).contains(&length)||offset>MAX_REVIEW_OLD{return Err("github_invalid_range");}
    let base=head(account).await?;
    validate_pinned_base(input,&base,offset)?;
    let (_,tree)=checked_tree(account,&json!({"base_sha":base})).await?;
    if previous_file(&tree,path)?.is_none(){return Err("github_file_missing");}
    let content=original_text(account,&base,path).await?;
    let mut output=text_range(&content,offset,length)?;
    output["base_sha"]=json!(base);output["repository"]=json!(account.repository);
    output["branch"]=json!(account.branch);output["path"]=json!(path);
    Ok(output)
}
fn safe_text(text:&str)->bool{
    !text.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t'))
}
fn exact_edits(original:&str,edits:&[Value])->Result<String,&'static str>{
    if edits.is_empty()||edits.len()>MAX_PATCH_EDITS{return Err("github_invalid_patch");}
    let mut spans=Vec::new();
    for edit in edits{
        let old=string(edit,"old")?;let new=string(edit,"new")?;
        if old.is_empty()||old==new||!safe_text(old)||!safe_text(new){return Err("github_invalid_patch");}
        let start=original.find(old).ok_or("github_patch_not_found")?;
        // Search after the first character, not the end of the match: overlapping
        // occurrences are also ambiguous (e.g. "aa" in "aaa").
        let advance=old.chars().next().ok_or("github_invalid_patch")?.len_utf8();
        if original[start+advance..].contains(old){return Err("github_patch_ambiguous");}
        spans.push((start,start+old.len(),new));
    }
    spans.sort_unstable_by_key(|s|s.0);
    if spans.windows(2).any(|s|s[0].1>s[1].0){return Err("github_patch_overlap");}
    let mut result=String::new();let mut cursor=0;
    for (start,end,new) in spans{
        result.push_str(&original[cursor..start]);result.push_str(new);cursor=end;
        if result.len()>MAX_PLAN_CONTENT{return Err("github_plan_too_large");}
    }
    result.push_str(&original[cursor..]);
    if result.len()>MAX_PLAN_CONTENT{return Err("github_plan_too_large");}
    if result==original{return Err("github_no_changes");}
    Ok(result)
}
async fn patch_plan(account:&Account,input:&Value)->Result<Value,&'static str>{
    let base=string(input,"base_sha")?;let message=string(input,"message")?;
    if !sha(base)||message.trim().is_empty()||message.len()>500||message.chars().any(|c|c.is_control()&&c!='\n'){
        return Err("github_invalid_plan");
    }
    let files=input["files"].as_array().ok_or("github_invalid_plan")?;
    if files.is_empty()||files.len()>MAX_FILES{return Err("github_invalid_plan");}
    let mut seen=std::collections::HashSet::new();let mut count=0usize;
    for file in files{
        let path=string(file,"path")?;
        if !valid_path(path)||!seen.insert(path){return Err("github_invalid_path");}
        let edits=file["edits"].as_array().ok_or("github_invalid_patch")?;
        count=count.saturating_add(edits.len());
        if edits.is_empty()||count>MAX_PATCH_EDITS{return Err("github_invalid_patch");}
        for e in edits{
            let old=string(e,"old")?;let new=string(e,"new")?;
            if old.is_empty()||old==new||!safe_text(old)||!safe_text(new){return Err("github_invalid_patch");}
        }
    }
    let (_,tree)=checked_tree(account,&json!({"base_sha":base})).await?;
    let mut rows=Vec::new();let(mut before_total,mut after_total)=(0usize,0usize);
    for file in files{
        let path=string(file,"path")?;
        if previous_file(&tree,path)?.is_none(){return Err("github_file_missing");}
        let original=original_text(account,base,path).await?;
        before_total=before_total.saturating_add(original.len());
        if before_total>MAX_REVIEW_OLD{return Err("github_review_too_large");}
        let changed=exact_edits(&original,file["edits"].as_array().ok_or("github_invalid_patch")?)?;
        after_total=after_total.saturating_add(changed.len());
        if after_total>MAX_PLAN_CONTENT{return Err("github_plan_too_large");}
        rows.push(json!({"path":path,"content":changed}));
    }
    if head(account).await?!=base{return Err("github_head_changed");}
    normalize_plan(&json!({"base_sha":base,"message":message,"files":rows}))
}
// Both preview and publication derive the same attributed message from the
// validated proposal. Attribution does not change the authenticated author.
fn attributed_commit_message(plan:&Value)->Result<String,&'static str>{
    Ok(evohime_tool_runtime::with_evohime_co_author(string(plan,"message")?))
}
pub(super) async fn preview(account:&Account,raw:&str)->Result<String,String>{
    let (account,plan)=approved_target(account,raw)?;
    let (_,old)=checked_tree(&account,&plan).await?;
    let base=string(&plan,"base_sha")?;
    let files=plan["files"].as_array().ok_or("github_invalid_plan")?;
    let mut rows=Vec::new();let mut total=0usize;let mut changed=false;
    for file in files{
        let path=string(file,"path")?;
        let previous=previous_file(&old,path)?;
        let delete=file["delete"]==true;
        if delete&&previous.is_none(){return Err("github_file_missing".into());}
        let before=if previous.is_some(){original_text(&account,base,path).await?}else{String::new()};
        total=total.saturating_add(before.len());
        if total>MAX_REVIEW_OLD{return Err("github_review_too_large".into());}
        let after=if delete{""}else{string(file,"content")?};
        let status=if delete{"delete"}else if previous.is_none(){"create"}else if before==after{"unchanged"}else{"modify"};
        changed|=status!="unchanged";
        let mut diff=diff_lines(&before,after)?;
        diff["path"]=json!(path);diff["status"]=json!(status);
        rows.push(diff);
    }
    if !changed{return Err("github_no_changes".into());}
    if head(&account).await?!=base{return Err("github_head_changed".into());}
    let result=json!({"repository":account.repository,"branch":account.branch,"base_sha":base,"message":attributed_commit_message(&plan)?,"files":rows}).to_string();
    if result.len()>768*1024{return Err("github_review_too_large".into());}
    Ok(result)
}
pub(super) async fn publish(account:&Account,raw:&str)->Result<String,String>{
    let (selected,plan)=approved_target(account,raw)?;
    let account=&selected;
    let (base_tree,old)=checked_tree(account,&plan).await?;
    let base=string(&plan,"base_sha")?;
    let files=plan["files"].as_array().ok_or("github_invalid_plan")?;
    let mut entries=Vec::new();
    for file in files{
        let path=string(file,"path")?;
        let previous=previous_file(&old,path)?;
        let mode=if let Some(entry)=previous{string(entry,"mode")?}else{"100644"};
        if file["delete"]==true{
            if previous.is_none(){return Err("github_file_missing".into());}
            entries.push(json!({"path":path,"mode":mode,"type":"blob","sha":null}));
        }else{
            entries.push(json!({"path":path,"mode":mode,"type":"blob","content":string(file,"content")?}));
        }
    }
    let tree=mutate(account,Method::POST,repo_route(account,&["git","trees"])?,json!({"base_tree":base_tree,"tree":entries})).await?;
    let tree_sha=string(&tree,"sha")?;
    if !sha(tree_sha)||tree_sha==base_tree{return Err("github_no_changes".into());}
    // Keep the authenticated user as author/committer; credit the agent with
    // the same official Git co-author trailer used by desktop EvoHime.
    let message=attributed_commit_message(&plan)?;
    let created=mutate(account,Method::POST,repo_route(account,&["git","commits"])?,json!({"message":message,"tree":tree_sha,"parents":[base]})).await?;
    let commit_sha=string(&created,"sha")?;
    if !sha(commit_sha){return Err("github_invalid_response".into());}
    if head(account).await?!=base{return Err("github_head_changed".into());}
    let mut parts=vec!["git","refs","heads"];parts.extend(account.branch.split('/'));
    // Never force. A concurrent ordinary branch advance rejects this update.
    let result=mutate(account,Method::PATCH,repo_route(account,&parts)?,json!({"sha":commit_sha,"force":false})).await;
    // A transport failure may occur after GitHub applied the update. Verify
    // instead of retrying a mutation or reporting success on speculation.
    let actual=head(account).await.map_err(|_|format!("github_push_unconfirmed:{commit_sha}"))?;
    if actual!=commit_sha{
        return Err(match result{Ok(_)=>format!("github_push_unconfirmed:{commit_sha}"),Err(e)=>format!("{e}:{commit_sha}")});
    }
    Ok(json!({"sha":commit_sha,"url":format!("https://github.com/{}/commit/{commit_sha}",account.repository),"branch":account.branch}).to_string())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cli_is_allowlisted(){
        assert_eq!(cli_operation("gh_cli","repo view"),Some("repo"));
        assert_eq!(cli_operation("git_cli","show"),Some("file"));
        assert_eq!(cli_operation("git_cli","push --force"),None);
        assert_eq!(cli_operation("gh_cli","api"),None);
        assert_eq!(cli_operation("gh_cli","auth token"),None);
        assert!(token_valid("gho_abcdefghijklmnopqrstuvwxyz123456"));
        assert!(token_valid("ghu_abcdefghijklmnopqrstuvwxyz123456"));
    }
    #[test]fn account_can_be_unbound_and_select_multiple_targets(){
        let account=Account::parse("gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),r#"{"login":"owner","id":123}"#).unwrap();
        assert!(account.repository.is_empty());
        assert_eq!(account.with_target("owner/one","main").unwrap().repository,"owner/one");
        assert_eq!(account.with_target("owner/two","dev").unwrap().id,123);
        assert!(account.with_target("owner/../bad","main").is_err());
    }
    #[test]fn write_target_requires_exact_project_binding(){
        let token="gho_abcdefghijklmnopqrstuvwxyz123456";
        let a=Account::parse(token.to_owned(),r#"{"login":"owner","id":123,"repository":"owner/test","branch":"main"}"#).unwrap();
        assert_eq!(select_write_target(&a,&json!({})).unwrap().repository,"owner/test");
        assert_eq!(select_write_target(&a,&json!({"repository":"OWNER/TEST","branch":"main"})).unwrap().repository,"owner/test");
        assert!(select_write_target(&a,&json!({"repository":"owner/EvoHime","branch":"main"})).is_err());
        assert!(select_write_target(&a,&json!({"branch":"dev"})).is_err());
        let unbound=Account::parse(token.to_owned(),r#"{"login":"owner","id":123}"#).unwrap();
        assert!(select_write_target(&unbound,&json!({"repository":"owner/test","branch":"main"})).is_err());
        let wrong=json!({"login":"owner","account_id":123,"repository":"owner/EvoHime","branch":"main"});
        assert!(approved_target(&a,&wrong.to_string()).is_err());
    }
    #[test]fn branch_projection_validates_names_and_head(){
        let rows=vec![
            json!({"name":"feature/mobile","commit":{"sha":"a".repeat(40)},"protected":true}),
            json!({"name":"../main","commit":{"sha":"b".repeat(40)}}),
            json!({"name":"dev","commit":{"sha":"invalid"}})
        ];
        let result=project_branches("owner/repo",&rows);
        assert_eq!(result.len(),1);
        assert_eq!(result[0]["branch"],"feature/mobile");
        assert_eq!(result[0]["protected"],true);
        assert_eq!(next_page(1,100),2);
        assert_eq!(next_page(1,99),0);
        assert_eq!(next_page(10000,100),0);
    }
    #[test]fn inspect_routes_are_read_only_and_validated(){
        let a=Account::parse("gho_abcdefghijklmnopqrstuvwxyz123456".to_owned(),r#"{"login":"owner","id":123,"repository":"owner/repo","branch":"main"}"#).unwrap();
        let url=inspect_route(&a,&json!({"operation":"pull_comments","number":42,"page":2})).unwrap();
        assert_eq!(url.host_str(),Some("api.github.com"));
        assert_eq!(url.path(),"/repos/owner/repo/issues/42/comments");
        assert!(url.query_pairs().any(|(k,v)|k=="page"&&v=="2"));
        assert!(inspect_route(&a,&json!({"operation":"commit_files","sha":"../main"})).is_err());
        assert!(inspect_route(&a,&json!({"operation":"pull","number":0})).is_err());
        assert!(inspect_route(&a,&json!({"operation":"pull_files","number":1,"page":0})).is_err());
        assert!(inspect_route(&a,&json!({"operation":"merge","number":1})).is_err());
    }
    #[test]fn inspect_projection_limits_patch_and_body(){
        let data=json!([{"filename":"src/a.rs","patch":"x".repeat(3000),"additions":3},{"filename":"image.png"}]);
        let result=inspect_projection(&data,&json!({"operation":"pull_files","number":1})).unwrap();
        assert_eq!(result["items"][0]["patch_truncated"],true);
        assert!(result["items"][0]["patch"].as_str().unwrap().chars().count()<=2500);
        assert_eq!(result["items"][1]["patch_available"],false);
        assert_eq!(result["next_page"],0);
        assert_eq!(inspect_projection(&json!({"number":1,"pull_request":{}}),&json!({"operation":"issue","number":1})),Err("github_use_pull"));
        let issue=inspect_projection(&json!({"number":1,"body":"x".repeat(7000)}),&json!({"operation":"issue","number":1})).unwrap();
        assert_eq!(issue["body_truncated"],true);
        assert_eq!(issue["body"].as_str().unwrap().chars().count(),6000);
    }
    #[test]fn review_diff_keeps_exact_changed_lines_and_numbers(){
        let d=diff_lines("a\nold\nkeep\nlast\n","a\nnew\nkeep\nlast").unwrap();
        assert_eq!(d["additions"],2);assert_eq!(d["deletions"],2);
        let rows=d["lines"].as_array().unwrap();
        assert_eq!(rows[0]["old"],2);assert_eq!(rows[0]["text"],"old\n");
        assert_eq!(rows[1]["new"],2);assert_eq!(rows[1]["text"],"new\n");
        assert_eq!(rows[3]["text"],"last");
        assert_eq!(diff_lines("same","same").unwrap()["lines"],json!([]));
        assert_eq!(diff_lines("a\r\n","a\n").unwrap()["deletions"],1);
    }
    #[test]fn review_diff_bounds_work_and_never_omits_changed_lines(){
        let before="a\n".repeat(600);let after="b\n".repeat(600);
        let d=diff_lines(&before,&after).unwrap();
        assert_eq!(d["coarse"],true);assert_eq!(d["lines"].as_array().unwrap().len(),1200);
        assert!(diff_lines(&"a\n".repeat(MAX_REVIEW_LINES+1),"").is_err());
        let tree=vec![json!({"path":"x","mode":"120000","type":"blob","sha":"a".repeat(40)})];
        assert_eq!(previous_file(&tree,"x"),Err("github_unsupported_file_type"));
        assert_eq!(previous_file(&tree,"x/y"),Err("github_path_conflict"));
    }
    #[test]fn tree_search_filters_sorts_and_paginates(){
        let oid="a".repeat(40);
        let mut tree:Vec<Value>=(0..23).rev().map(|i|json!({"path":format!("src/File{i:02}.rs"),"type":"blob","mode":"100644","sha":oid,"size":12})).collect();
        tree.push(json!({"path":"src","type":"tree","mode":"040000","sha":oid}));
        tree.push(json!({"path":"src-other/File00.rs","type":"blob","mode":"100644","sha":oid}));
        tree.push(json!({"path":"src/link","type":"blob","mode":"120000","sha":oid}));
        tree.push(json!({"path":"../unsafe","type":"blob","mode":"100644","sha":oid}));
        let filter=json!({"prefix":"src","query":"FILE","kind":"file"});
        let page=tree_page(&tree,&filter,0).unwrap();
        assert_eq!(page["total"],23);assert_eq!(page["next_offset"],20);
        assert_eq!(page["items"][0]["path"],"src/File00.rs");
        assert_eq!(page["skipped_unsupported"],1);
        let tail=tree_page(&tree,&filter,20).unwrap();
        assert_eq!(tail["items"].as_array().unwrap().len(),3);
        assert_eq!(tail["items"][0]["path"],"src/File20.rs");
        assert!(tail["next_offset"].is_null());
        assert_eq!(tree_page(&tree,&json!({"prefix":"src","kind":"directory"}),0).unwrap()["total"],1);
        assert_eq!(tree_page(&tree,&json!({"prefix":"src","query":"link"}),0).unwrap()["items"][0]["kind"],"symlink");
        assert!(tree_page(&tree,&filter,24).is_err());
        assert!(tree_page(&tree,&json!({"prefix":"../"}),0).is_err());
    }
    #[test]fn literal_search_is_numbered_bounded_and_resumable(){
        let text=(0..23).map(|i|format!("item {i}: needle\r\n")).collect::<String>();
        let first=search_file_page(&text,"needle",true,0).unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(),10);
        assert_eq!(first["items"][0]["line"],1);
        assert_eq!(first["next_offset"],10);
        let second=search_file_page(&text,"needle",true,10).unwrap();
        assert_eq!(second["items"][0]["line"],11);
        assert_eq!(second["next_offset"],20);
        let last=search_file_page(&text,"needle",true,20).unwrap();
        assert_eq!(last["items"].as_array().unwrap().len(),3);
        assert!(last["next_offset"].is_null());
        assert_eq!(search_file_page("ÉVA\n","éva",false,0).unwrap()["items"][0]["text"],"ÉVA");
        assert_eq!(search_file_page("ÉVA\n","éva",true,0).unwrap()["items"],json!([]));
        let long=format!("{}needle","x".repeat(900));
        let line=search_file_page(&long,"needle",true,0).unwrap();
        assert_eq!(line["items"][0]["truncated"],true);
        assert_eq!(line["items"][0]["match_visible"],true);
        assert!(search_file_page("a","a",true,2).is_err());
        assert!(file_search_options(&json!({"query":""})).is_err());
        assert!(file_search_options(&json!({"query":"x","case_sensitive":5})).is_err());
    }
    #[test]fn continuation_requires_same_base(){
        let base="a".repeat(40);
        assert!(validate_pinned_base(&json!({}),&base,0).is_ok());
        assert_eq!(validate_pinned_base(&json!({}),&base,1),Err("github_base_required"));
        assert!(validate_pinned_base(&json!({"base_sha":base}),&base,1).is_ok());
        assert_eq!(validate_pinned_base(&json!({"base_sha":"b".repeat(40)}),&base,1),Err("github_head_changed"));
        assert_eq!(validate_pinned_base(&json!({"base_sha":"wrong"}),&base,0),Err("github_invalid_ref"));
    }
    #[test]fn range_preserves_unicode_and_continues_exactly(){
        let text="aé\n猫🦊z";
        let a=text_range(text,0,3).unwrap();
        assert_eq!(a["text"],"aé\n");assert_eq!(a["next_offset"],3);
        let b=text_range(text,3,3).unwrap();
        assert_eq!(b["text"],"猫🦊z");assert_eq!(b["start_line"],2);
        assert!(b["next_offset"].is_null());
        assert_eq!(text_range(text,6,1).unwrap()["text"],"");
        assert!(text_range(text,7,1).is_err());assert!(text_range(text,0,4001).is_err());
    }
    #[test]fn patches_use_original_offsets_and_preserve_unedited_text(){
        let original="α\r\nfirst\r\nsecond\r\n";
        let edits=vec![json!({"old":"second","new":"last"}),json!({"old":"first","new":"first plus"})];
        assert_eq!(exact_edits(original,&edits).unwrap(),"α\r\nfirst plus\r\nlast\r\n");
        assert_eq!(exact_edits("a\nb\n",&[json!({"old":"b\n","new":""})]).unwrap(),"a\n");
        assert_eq!(exact_edits("abc",&[json!({"old":"missing","new":"x"})]),Err("github_patch_not_found"));
        assert_eq!(exact_edits("aaa",&[json!({"old":"aa","new":"x"})]),Err("github_patch_ambiguous"));
        assert_eq!(exact_edits("abcdef",&[json!({"old":"abc","new":"x"}),json!({"old":"cde","new":"y"})]),Err("github_patch_overlap"));
        assert_eq!(exact_edits("abc",&[json!({"old":"","new":"x"})]),Err("github_invalid_patch"));
        assert_eq!(exact_edits("abc",&[json!({"old":"abc","new":"abc"})]),Err("github_invalid_patch"));
        assert_eq!(exact_edits("abc",&[json!({"old":"abc","new":"x".repeat(MAX_PLAN_CONTENT+1)})]),Err("github_plan_too_large"));
    }
    #[test]fn rejects_unsafe_targets(){
        assert!(target("owner/repo","main").is_ok());
        assert!(target("owner/repo","feature/mobile").is_ok());
        assert!(target("owner/repo","../main").is_err());
        assert!(target("owner/repo/other","main").is_err());
        assert!(!valid_path("../file"));assert!(!valid_path(".git/config"));
        assert!(!valid_path("a/%2e%2e/b"));
    }
    #[test]fn attributed_commit_message_matches_desktop_and_is_idempotent(){
        let trailer=evohime_tool_runtime::EVOHIME_CO_AUTHOR_TRAILER;
        let plain=attributed_commit_message(&json!({"message":"Add page"})).unwrap();
        assert_eq!(plain,format!("Add page\n\n{trailer}"));
        assert_eq!(attributed_commit_message(&json!({"message":plain})).unwrap(),plain);
        let signed="Add page\n\nSigned-off-by: Dev <dev@example.com>";
        assert_eq!(attributed_commit_message(&json!({"message":signed})).unwrap(),format!("{signed}\n{trailer}"));
        assert!(attributed_commit_message(&json!({})).is_err());
    }
    #[test]fn proposal_is_bounded_and_normalized(){
        let base="a".repeat(40);
        let v=json!({"base_sha":base,"message":"Edit","files":[{"path":"src/a.rs","content":"new"},{"path":"old.txt","delete":true}]});
        let p=normalize_plan(&v).unwrap();
        assert_eq!(p["files"][0]["delete"],false);assert_eq!(p["files"][1]["delete"],true);
        assert!(normalize_plan(&json!({"base_sha":"a".repeat(40),"message":"x","files":[{"path":"a","content":"1"},{"path":"a/b","content":"2"}]})).is_err());
        assert!(normalize_plan(&json!({"base_sha":"a".repeat(40),"message":"x","files":[{"path":"a","content":"x".repeat(MAX_PLAN_CONTENT+1)}]})).is_err());
    }
}
