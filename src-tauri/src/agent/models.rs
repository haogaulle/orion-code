//! The models each agent CLI can actually run, asked where the CLI itself would
//! ask (modelled on magpie's provider catalog, github.com/yetone/magpie):
//!
//! * **Codex** — the provider `config.toml` selects. A custom
//!   `[model_providers.x]` is asked at its own `base_url/models`; the built-in
//!   OpenAI provider signed in with ChatGPT is asked at the ChatGPT backend
//!   (`/backend-api/codex/models`, the list Codex CLI itself fetches and keeps in
//!   `models_cache.json`, which is the fallback); with an API key, OpenAI's
//!   `/v1/models`.
//! * **Claude Code** — a custom `ANTHROPIC_BASE_URL` (env or the `env` block of
//!   `settings.json`) is asked at its `/v1/models` with the same key Claude Code
//!   sends; an `ANTHROPIC_API_KEY` alone asks Anthropic's `/v1/models`. A
//!   subscription sign-in is never used to call Anthropic: its list is the
//!   aliases, models.dev's anthropic catalog, and the extra models Anthropic told
//!   Claude Code the account has (`.claude.json`, `additionalModelOptionsCache`).

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub desc: Option<String>,
    /// Reasoning levels the catalog lists for this model (Codex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<super::effort::EffortOption>>,
    /// Whether the catalog offers this model a fast tier (Codex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast: Option<bool>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelList {
    pub models: Vec<ModelOption>,
    /// Where the list came from, shown in the picker.
    pub source: String,
    /// Why the live list could not be read, when it could not (the list may
    /// still hold a fallback).
    pub error: Option<String>,
}

const TTL: Duration = Duration::from_secs(10 * 60);
const TIMEOUT: Duration = Duration::from_secs(8);

fn cache() -> &'static Mutex<HashMap<String, (Instant, ModelList)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, ModelList)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// The model list of `agent`, cached for a few minutes unless `refresh`.
pub fn list(agent: &str, bin: &str, refresh: bool) -> ModelList {
    if !refresh {
        if let Some((at, l)) = cache().lock().get(agent) {
            if at.elapsed() < TTL {
                return l.clone();
            }
        }
    }
    let l = match agent {
        "claude" => claude_list(),
        "antigravity" => antigravity_list(bin),
        _ => codex_list(bin),
    };
    if l.error.is_none() || !l.models.is_empty() {
        cache().lock().insert(agent.to_string(), (Instant::now(), l.clone()));
    }
    l
}

fn opt(id: &str, label: Option<&str>, desc: Option<String>) -> ModelOption {
    let label = label.map(str::trim).filter(|l| !l.is_empty()).unwrap_or(id);
    ModelOption { id: id.to_string(), label: label.to_string(), desc: desc.filter(|d| !d.trim().is_empty()), efforts: None, fast: None }
}

fn push_unique(out: &mut Vec<ModelOption>, o: ModelOption) {
    if !out.iter().any(|x| x.id == o.id) {
        out.push(o);
    }
}

// ---------------------------------------------------------------- HTTP

fn agent(url: &str) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        // ureq reads HTTP(S)_PROXY but not NO_PROXY: a local provider (Ollama,
        // LM Studio) or one the user exempted is asked directly.
        .try_proxy_from_env(!bypass_proxy(&host_of(url)))
        .user_agent(concat!("orion-code/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn bypass_proxy(host: &str) -> bool {
    let host = host.rsplit_once('@').map_or(host, |x| x.1);
    let name = if host.starts_with('[') { host.split(']').next().unwrap_or(host).trim_start_matches('[') } else { host.split(':').next().unwrap_or(host) };
    let name = name.to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") || name == "::1" || name.starts_with("127.") {
        return true;
    }
    let list = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")).unwrap_or_default();
    list.split(',').map(|e| e.trim().trim_start_matches("*.").trim_start_matches('.').to_ascii_lowercase()).filter(|e| !e.is_empty()).any(|e| {
        e == "*" || name == e || name.ends_with(&format!(".{e}"))
    })
}

fn get_json(url: &str, headers: &[(String, String)]) -> Result<Value, String> {
    let mut req = agent(url).get(url).set("Accept", "application/json");
    for (k, v) in headers {
        req = req.set(k, v);
    }
    match req.call() {
        Ok(res) => {
            let text = res.into_string().map_err(|e| format!("{url}: {e}"))?;
            serde_json::from_str(&text).map_err(|_| format!("{url}: 返回的不是 JSON"))
        }
        Err(ureq::Error::Status(code, res)) => {
            let body = res.into_string().unwrap_or_default();
            Err(format!("{url}: HTTP {code} {}", error_message(&body)).trim_end().to_string())
        }
        // a transport error names the URL itself
        Err(e) => Err(e.to_string()),
    }
}

/// The message of a vendor's JSON error body, or a trimmed excerpt of it.
fn error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let e = v.get("error").unwrap_or(&v);
        if let Some(m) = e.get("message").and_then(Value::as_str).or_else(|| e.as_str()) {
            return m.to_string();
        }
    }
    body.chars().take(160).collect()
}

/// Whether an API base has a version segment (v1, v4, v1beta...) in its path,
/// and so is the vendor's API as it stands, with no `/v1` left out.
fn versioned(base: &str) -> bool {
    let rest = base.split_once("://").map(|x| x.1).unwrap_or(base);
    let path = rest.split_once('/').map(|x| x.1).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.split('/').any(|s| {
        let b = s.as_bytes();
        b.len() >= 2 && (b[0] == b'v' || b[0] == b'V') && b[1].is_ascii_digit()
    })
}

/// The URLs a model list is looked for at around `base`, in order.
fn list_urls(base: &str, anthropic: bool) -> Vec<String> {
    let base = base.trim().trim_end_matches('/');
    let mut urls: Vec<String> = Vec::new();
    let mut add = |u: String| {
        if !urls.contains(&u) {
            urls.push(u);
        }
    };
    if anthropic && !versioned(base) {
        // Claude Code posts to {base}/v1/messages, so {base}/v1/models is its list.
        add(format!("{base}/v1/models"));
    }
    add(format!("{base}/models"));
    if anthropic || !versioned(base) {
        add(format!("{base}/v1/models"));
        let mut root = base;
        for suffix in ["/anthropic", "/apps/anthropic", "/api/anthropic", "/claude", "/v1", "/api", "/api/v1"] {
            root = root.strip_suffix(suffix).unwrap_or(root);
        }
        add(format!("{root}/v1/models"));
        add(format!("{root}/models"));
    }
    urls
}

/// Reads one page of an OpenAI- or Anthropic-style model list.
/// Returns (models, has_more, last_id).
fn parse_page(v: &Value) -> (Vec<ModelOption>, bool, Option<String>) {
    let rows = v
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .or_else(|| v.get("models").and_then(Value::as_array))
        .or_else(|| v.as_array());
    let mut out = Vec::new();
    let mut created = Vec::new();
    for r in rows.into_iter().flatten() {
        let id = r
            .get("id")
            .or_else(|| r.get("slug"))
            .or_else(|| r.get("name"))
            .and_then(Value::as_str)
            .map(|s| s.trim().strip_prefix("models/").unwrap_or(s.trim()))
            .filter(|s| !s.is_empty());
        let Some(id) = id else { continue };
        let label = r.get("display_name").or_else(|| r.get("displayName")).and_then(Value::as_str);
        let desc = r.get("owned_by").and_then(Value::as_str).filter(|o| !o.is_empty() && *o != "system").map(String::from);
        created.push(r.get("created").and_then(Value::as_i64));
        out.push(opt(id, label, desc));
    }
    // OpenAI-style lists come in no particular order: newest first when every
    // row says when it was made.
    if !created.is_empty() && created.iter().all(Option::is_some) && v.get("has_more").is_none() {
        let mut both: Vec<_> = out.into_iter().zip(created).collect();
        both.sort_by(|a, b| b.1.cmp(&a.1));
        out = both.into_iter().map(|x| x.0).collect();
    }
    let more = v.get("has_more").and_then(Value::as_bool).unwrap_or(false);
    let last = v.get("last_id").and_then(Value::as_str).map(String::from);
    (out, more, last)
}

/// Asks one list URL to its end, following Anthropic-style paging.
fn fetch_one(url: &str, headers: &[(String, String)]) -> Result<Vec<ModelOption>, String> {
    let mut out: Vec<ModelOption> = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..20 {
        let at = match &after {
            None => url.to_string(),
            Some(a) => {
                let sep = if url.contains('?') { '&' } else { '?' };
                format!("{url}{sep}limit=1000&after_id={}", urlencode(a))
            }
        };
        let v = get_json(&at, headers)?;
        let (ms, more, last) = parse_page(&v);
        for m in ms {
            push_unique(&mut out, m);
        }
        match (more, last) {
            (true, Some(l)) if after.as_deref() != Some(&l) => after = Some(l),
            _ => break,
        }
    }
    if out.is_empty() {
        return Err(format!("{url}: 没有列出模型"));
    }
    Ok(out)
}

/// Asks the usual list URLs around `base` until one answers with models.
/// Returns the models and the URL that answered.
fn fetch_list(base: &str, headers: &[(String, String)], anthropic: bool) -> Result<(Vec<ModelOption>, String), String> {
    let mut errs = Vec::new();
    for u in list_urls(base, anthropic) {
        match fetch_one(&u, headers) {
            Ok(ms) => return Ok((ms, u)),
            Err(e) => errs.push(e),
        }
    }
    Err(errs.join("；"))
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|x| x.1).unwrap_or(url);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_string()
}

// ---------------------------------------------------------------- Claude

fn claude_config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
}

/// `.claude.json`, Claude Code's global state file.
fn claude_state_file() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(d).join(".claude.json"));
    }
    dirs::home_dir().map(|h| h.join(".claude.json"))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The environment Claude Code runs with: the process's, with the `env` block
/// of the user's settings.json applied over it, as Claude Code applies it.
pub fn claude_env() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    if let Some(dir) = claude_config_dir() {
        for f in ["settings.json", "settings.local.json"] {
            if let Some(Value::Object(e)) = read_json(&dir.join(f)).and_then(|v| v.get("env").cloned()) {
                for (k, v) in e {
                    if let Some(s) = v.as_str() {
                        env.insert(k, s.to_string());
                    } else if !v.is_null() {
                        env.insert(k, v.to_string());
                    }
                }
            }
        }
    }
    env.retain(|_, v| !v.trim().is_empty());
    env
}

const CLAUDE_ALIASES: [(&str, &str, &str, &str); 3] = [
    ("opus", "Opus", "ANTHROPIC_DEFAULT_OPUS_MODEL", "最强，适合复杂任务"),
    ("sonnet", "Sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL", "均衡，日常编码"),
    ("haiku", "Haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "最快，简单任务"),
];

/// Models the user configured for Claude Code by env (ANTHROPIC_MODEL and the
/// alias overrides), which a third-party provider is usually set up with.
fn claude_configured(env: &HashMap<String, String>) -> Vec<ModelOption> {
    let mut out = Vec::new();
    if let Some(m) = env.get("ANTHROPIC_MODEL") {
        push_unique(&mut out, opt(m.trim(), None, Some("ANTHROPIC_MODEL".into())));
    }
    for (alias, _, key, _) in CLAUDE_ALIASES {
        if let Some(m) = env.get(key) {
            push_unique(&mut out, opt(m.trim(), None, Some(format!("{alias} · {key}"))));
        }
    }
    if let Some(m) = env.get("ANTHROPIC_SMALL_FAST_MODEL") {
        push_unique(&mut out, opt(m.trim(), None, Some("ANTHROPIC_SMALL_FAST_MODEL".into())));
    }
    out
}

fn claude_aliases(env: &HashMap<String, String>) -> Vec<ModelOption> {
    CLAUDE_ALIASES
        .iter()
        .map(|(alias, label, key, desc)| {
            let d = match env.get(*key) {
                Some(m) => format!("{desc} · {}", m.trim()),
                None => desc.to_string(),
            };
            opt(alias, Some(label), Some(d))
        })
        .collect()
}

fn claude_list() -> ModelList {
    let env = claude_env();
    let base = env.get("ANTHROPIC_BASE_URL").map(|b| b.trim().trim_end_matches('/').to_string());
    let official = base.as_deref().map_or(true, |b| host_of(b).eq_ignore_ascii_case("api.anthropic.com"));
    // The key Claude Code sends: an auth token as Bearer, an API key as x-api-key.
    let mut headers = vec![("anthropic-version".to_string(), "2023-06-01".to_string())];
    let token = env.get("ANTHROPIC_AUTH_TOKEN");
    let key = env.get("ANTHROPIC_API_KEY");
    if let Some(t) = token {
        headers.push(("Authorization".into(), format!("Bearer {}", t.trim())));
    }
    if let Some(k) = key {
        headers.push(("x-api-key".into(), k.trim().to_string()));
    }
    let configured = claude_configured(&env);

    if let (Some(base), false) = (base.as_deref(), official) {
        // A third-party or relay provider: its own list is what it serves.
        return match fetch_list(base, &headers, true) {
            Ok((ms, url)) => {
                let mut out = configured;
                for m in ms {
                    push_unique(&mut out, m);
                }
                ModelList { models: out, source: url, error: None }
            }
            Err(e) => {
                let mut out = configured;
                out.extend(claude_aliases(&env));
                ModelList { models: out, source: format!("{base}（未能获取）"), error: Some(e) }
            }
        };
    }

    let mut out = claude_aliases(&env);
    for m in configured {
        push_unique(&mut out, m);
    }
    if token.is_some() || key.is_some() {
        let base = base.unwrap_or_else(|| "https://api.anthropic.com".into());
        match fetch_list(&base, &headers, true) {
            Ok((ms, url)) => {
                for m in ms {
                    push_unique(&mut out, m);
                }
                return ModelList { models: out, source: url, error: None };
            }
            Err(e) => return with_catalog(out, Some(e)),
        }
    }
    with_catalog(out, None)
}

/// The subscription list: what Anthropic told Claude Code the account has,
/// then models.dev's anthropic catalog.
fn with_catalog(mut out: Vec<ModelOption>, err: Option<String>) -> ModelList {
    let mut sources = vec!["Claude Code"];
    if let Some(v) = claude_state_file().and_then(|p| read_json(&p)) {
        for m in claude_account_models(&v) {
            push_unique(&mut out, m);
        }
    }
    let mut err = err;
    match models_dev_anthropic() {
        Ok(ms) => {
            sources.push("models.dev");
            for m in ms {
                push_unique(&mut out, m);
            }
        }
        Err(e) => {
            if err.is_none() {
                err = Some(e);
            }
        }
    }
    ModelList { models: out, source: sources.join(" + "), error: err }
}

/// The models Claude Code's /model picker offers beyond its own, and the ones
/// the account is entitled to, from `.claude.json`.
fn claude_account_models(v: &Value) -> Vec<ModelOption> {
    let mut out = Vec::new();
    for o in v.get("additionalModelOptionsCache").and_then(Value::as_array).into_iter().flatten() {
        if o.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(id) = o.get("value").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "default") else { continue };
        let desc = o.get("description").and_then(Value::as_str).map(String::from).or_else(|| Some("账户可用".into()));
        push_unique(&mut out, opt(id, o.get("label").and_then(Value::as_str), desc));
    }
    for a in v.get("modelAccessCache").and_then(Value::as_array).into_iter().flatten() {
        if a.get("entitled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        if let Some(id) = a.get("apiName").and_then(Value::as_str).map(str::trim).filter(|s| s.starts_with("claude-")) {
            push_unique(&mut out, opt(id, None, Some("账户可用".into())));
        }
    }
    out
}

fn models_dev_anthropic() -> Result<Vec<ModelOption>, String> {
    static C: OnceLock<Mutex<Option<(Instant, Vec<ModelOption>)>>> = OnceLock::new();
    let c = C.get_or_init(Default::default);
    if let Some((at, ms)) = &*c.lock() {
        if at.elapsed() < Duration::from_secs(6 * 3600) {
            return Ok(ms.clone());
        }
    }
    let v = get_json("https://models.dev/api.json", &[])?;
    let ms = parse_models_dev(&v, "anthropic");
    if ms.is_empty() {
        return Err("models.dev: 没有 anthropic 模型".into());
    }
    *c.lock() = Some((Instant::now(), ms.clone()));
    Ok(ms)
}

fn parse_models_dev(v: &Value, provider: &str) -> Vec<ModelOption> {
    let Some(models) = v.get(provider).and_then(|p| p.get("models")).and_then(Value::as_object) else { return Vec::new() };
    let ids: HashSet<&str> = models.keys().map(String::as_str).collect();
    let mut rows: Vec<(&str, &str, &str)> = models
        .iter()
        .filter(|(_, m)| m.get("status").and_then(Value::as_str) != Some("deprecated"))
        // a dated snapshot beside its undated id is the same model
        .filter(|(id, _)| !dated_twin(id, &ids))
        .map(|(id, m)| {
            let name = m.get("name").and_then(Value::as_str).unwrap_or(id);
            let date = m.get("release_date").and_then(Value::as_str).unwrap_or("");
            (id.as_str(), name.trim_end_matches(" (latest)"), date)
        })
        .collect();
    rows.sort_by(|a, b| b.2.cmp(a.2).then(a.0.cmp(b.0)));
    rows.into_iter().map(|(id, name, date)| opt(id, Some(name), Some(if date.is_empty() { id.to_string() } else { format!("{id} · {date}") }))).collect()
}

fn dated_twin(id: &str, ids: &HashSet<&str>) -> bool {
    match id.rsplit_once('-') {
        Some((stem, d)) if d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()) => ids.contains(stem),
        _ => false,
    }
}

// ---------------------------------------------------------------- Codex

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
}

/// The provider Codex is configured to use: its id and its table, when the
/// user defined one.
fn codex_provider(cfg: &toml::Table) -> (String, Option<toml::Table>) {
    let profile = cfg.get("profile").and_then(|p| p.as_str());
    let from_profile = profile
        .and_then(|p| cfg.get("profiles")?.get(p)?.get("model_provider")?.as_str())
        .map(String::from);
    let id = from_profile.or_else(|| cfg.get("model_provider").and_then(|p| p.as_str()).map(String::from)).unwrap_or_else(|| "openai".into());
    let table = cfg.get("model_providers").and_then(|t| t.get(&id)).and_then(|t| t.as_table()).cloned();
    (id, table)
}

fn codex_list(bin: &str) -> ModelList {
    let Some(home) = codex_home() else { return ModelList { error: Some("找不到用户目录".into()), ..Default::default() } };
    let cfg: toml::Table = std::fs::read_to_string(home.join("config.toml")).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
    let (id, table) = codex_provider(&cfg);

    if let Some(t) = table.filter(|t| t.get("base_url").is_some()) {
        return codex_custom(&id, &t);
    }
    match id.as_str() {
        "oss" | "ollama" => {
            let base = std::env::var("CODEX_OSS_BASE_URL").unwrap_or_else(|_| {
                let port = std::env::var("CODEX_OSS_PORT").unwrap_or_else(|_| "11434".into());
                format!("http://localhost:{port}/v1")
            });
            return generic(&base, &[], &id);
        }
        "lmstudio" => return generic("http://localhost:1234/v1", &[], "lmstudio"),
        _ => {}
    }
    codex_openai(&home, bin)
}

fn generic(base: &str, headers: &[(String, String)], name: &str) -> ModelList {
    match fetch_list(base, headers, false) {
        Ok((ms, url)) => ModelList { models: ms, source: url, error: None },
        Err(e) => ModelList { models: Vec::new(), source: format!("{name}（未能获取）"), error: Some(e) },
    }
}

/// A user-defined `[model_providers.x]`: asked as Codex would call it.
fn codex_custom(id: &str, t: &toml::Table) -> ModelList {
    let base = t.get("base_url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let mut headers = Vec::new();
    let key = t
        .get("env_key")
        .and_then(|v| v.as_str())
        .and_then(|k| std::env::var(k).ok())
        .or_else(|| t.get("experimental_bearer_token").and_then(|v| v.as_str()).map(String::from))
        .filter(|k| !k.trim().is_empty());
    if let Some(k) = key {
        headers.push(("Authorization".to_string(), format!("Bearer {}", k.trim())));
    }
    if let Some(h) = t.get("http_headers").and_then(|v| v.as_table()) {
        for (k, v) in h {
            if let Some(v) = v.as_str() {
                headers.push((k.clone(), v.to_string()));
            }
        }
    }
    if let Some(h) = t.get("env_http_headers").and_then(|v| v.as_table()) {
        for (k, v) in h {
            if let Some(v) = v.as_str().and_then(|e| std::env::var(e).ok()) {
                headers.push((k.clone(), v));
            }
        }
    }
    let name = t.get("name").and_then(|v| v.as_str()).unwrap_or(id);
    let query: Vec<String> = t
        .get("query_params")
        .and_then(|v| v.as_table())
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|v| format!("{}={}", urlencode(k), urlencode(v))))
        .collect();
    if query.is_empty() {
        return generic(&base, &headers, name);
    }
    // Azure-style api-version etc. ride on every request, the list's too.
    let url = format!("{}/models?{}", base.trim_end_matches('/'), query.join("&"));
    match fetch_one(&url, &headers) {
        Ok(ms) => ModelList { models: ms, source: url, error: None },
        Err(e) => ModelList { models: Vec::new(), source: format!("{name}（未能获取）"), error: Some(e) },
    }
}

/// The built-in OpenAI provider: the ChatGPT backend for a ChatGPT sign-in,
/// OpenAI's API for an API key, and Codex CLI's own cache when neither answers.
fn codex_openai(home: &Path, bin: &str) -> ModelList {
    let auth = read_json(&home.join("auth.json"));
    let cache = read_json(&home.join("models_cache.json"));
    let tokens = auth.as_ref().and_then(|a| a.get("tokens")).filter(|t| t.get("access_token").and_then(Value::as_str).is_some_and(|s| !s.is_empty()));
    let api_key = auth
        .as_ref()
        .and_then(|a| a.get("OPENAI_API_KEY"))
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| std::env::var("OPENAI_API_KEY").ok())
        .filter(|k| !k.trim().is_empty());
    let api_mode = auth.as_ref().and_then(|a| a.get("auth_mode")).and_then(Value::as_str) == Some("apikey") || tokens.is_none();

    let mut err = None;
    if !api_mode {
        let t = tokens.unwrap();
        let ver = codex_version(bin, cache.as_ref());
        match chatgpt_models(t, &ver) {
            Ok(ms) => return ModelList { models: ms, source: "ChatGPT 账户".into(), error: None },
            Err(e) => err = Some(e),
        }
    } else if let Some(k) = api_key {
        let base = std::env::var("OPENAI_BASE_URL").ok().filter(|b| !b.trim().is_empty()).unwrap_or_else(|| "https://api.openai.com/v1".into());
        let official = host_of(&base).eq_ignore_ascii_case("api.openai.com");
        match fetch_list(&base, &[("Authorization".into(), format!("Bearer {}", k.trim()))], false) {
            Ok((ms, url)) => {
                let ms: Vec<_> = if official { ms.into_iter().filter(|m| openai_chat_model(&m.id)).collect() } else { ms };
                return ModelList { models: ms, source: url, error: None };
            }
            Err(e) => err = Some(e),
        }
    }
    if let Some(ms) = cache.as_ref().map(parse_codex_models).filter(|m| !m.is_empty()) {
        return ModelList { models: ms, source: "Codex 缓存（models_cache.json）".into(), error: err };
    }
    ModelList { models: Vec::new(), source: "Codex".into(), error: err.or_else(|| Some("Codex 未登录，也没有模型缓存".into())) }
}

fn chatgpt_models(tokens: &Value, ver: &str) -> Result<Vec<ModelOption>, String> {
    let access = tokens.get("access_token").and_then(Value::as_str).unwrap_or("");
    let mut headers = vec![
        ("Authorization".to_string(), format!("Bearer {access}")),
        ("originator".to_string(), "codex_cli_rs".to_string()),
        ("version".to_string(), ver.to_string()),
        ("User-Agent".to_string(), format!("codex_cli_rs/{ver}")),
    ];
    if let Some(id) = tokens.get("account_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        headers.push(("chatgpt-account-id".into(), id.to_string()));
    }
    let url = format!("https://chatgpt.com/backend-api/codex/models?client_version={}", urlencode(ver));
    let v = get_json(&url, &headers)?;
    let ms = parse_codex_models(&v);
    if ms.is_empty() {
        return Err("ChatGPT 没有列出 Codex 模型".into());
    }
    Ok(ms)
}

/// The Codex model catalog (`/backend-api/codex/models`, `models_cache.json`):
/// listed entries by priority.
fn parse_codex_models(v: &Value) -> Vec<ModelOption> {
    let mut rows: Vec<&Value> = v
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| m.get("visibility").and_then(Value::as_str) != Some("hide"))
        .filter(|m| m.get("slug").and_then(Value::as_str).is_some_and(|s| !s.is_empty()))
        .collect();
    rows.sort_by_key(|m| m.get("priority").and_then(Value::as_i64).unwrap_or(i64::MAX));
    rows.into_iter()
        .map(|m| {
            let slug = m["slug"].as_str().unwrap_or_default();
            ModelOption {
                efforts: codex_efforts(m),
                fast: Some(codex_fast(m)),
                ..opt(slug, m.get("display_name").and_then(Value::as_str), m.get("description").and_then(Value::as_str).map(String::from))
            }
        })
        .collect()
}

/// `supported_reasoning_levels` of a catalog entry: `{effort, description}`
/// objects (or bare names).
fn codex_efforts(m: &Value) -> Option<Vec<super::effort::EffortOption>> {
    let levels = m.get("supported_reasoning_levels")?.as_array()?;
    let out: Vec<_> = levels
        .iter()
        .filter_map(|l| {
            let id = l.as_str().or_else(|| l.get("effort").and_then(Value::as_str)).and_then(super::effort::valid_effort)?;
            let desc = l.get("description").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()).map(String::from);
            Some(super::effort::EffortOption { id, desc })
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Whether a catalog entry offers Fast mode: a `priority` (or `fast`) entry in
/// `service_tiers`, or `fast` in the older `additional_speed_tiers`.
fn codex_fast(m: &Value) -> bool {
    let ids = |k: &str| -> Vec<String> {
        m.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str().or_else(|| t.get("id").and_then(Value::as_str)))
            .map(str::to_ascii_lowercase)
            .collect()
    };
    ids("service_tiers").iter().chain(ids("additional_speed_tiers").iter()).any(|t| t == "priority" || t == "fast")
}

/// The Codex CLI version the ChatGPT backend is asked for: it lists only the
/// models a client this new can run.
fn codex_version(bin: &str, cache: Option<&Value>) -> String {
    let semver = |s: &str| -> Option<String> {
        s.split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .find(|p| p.split('.').count() == 3 && p.split('.').all(|x| !x.is_empty()))
            .map(String::from)
    };
    let cli = crate::proc::resolve(bin).and_then(|p| {
        crate::proc::command(&p.to_string_lossy())
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| semver(&String::from_utf8_lossy(&o.stdout)))
    });
    cli.or_else(|| cache.and_then(|c| c.get("client_version")).and_then(Value::as_str).and_then(semver)).unwrap_or_else(|| "0.169.1".into())
}

/// Whether an id on OpenAI's own list is a chat/coding model Codex can run.
fn openai_chat_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let family = id.starts_with("gpt-") || id.starts_with("codex") || (id.starts_with('o') && id.as_bytes().get(1).is_some_and(u8::is_ascii_digit));
    let other = ["audio", "realtime", "tts", "transcribe", "image", "search", "embedding", "instruct", "moderation", "dall-e", "whisper"];
    family && !other.iter().any(|o| id.contains(o))
}

// ---------------------------------------------------------------- Antigravity

const AGY_EFFORT_ORDER: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Strips trailing `(XHigh)` / `(High)` / `(Medium)` / `(Low)` / `(Max)` from a label.
fn strip_effort_label(label: &str) -> String {
    let t = label.trim();
    for suffix in ["(XHigh)", "(High)", "(Medium)", "(Low)", "(Max)", "(xhigh)", "(high)", "(medium)", "(low)", "(max)"] {
        if let Some(base) = t.strip_suffix(suffix) {
            let base = base.trim();
            if !base.is_empty() {
                return base.to_string();
            }
        }
    }
    t.to_string()
}

/// Parses `agy models` stdout (lines of `<slug>  <Display Name>`) into base models,
/// grouping effort-suffixed variants (e.g. `gemini-4-neon-xhigh`, `...-low`) under one
/// model with its exact `efforts` list.
fn parse_agy_models(text: &str) -> Vec<ModelOption> {
    let mut order: Vec<String> = Vec::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    let mut efforts_by_base: HashMap<String, Vec<String>> = HashMap::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(slug) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        // Skip header rows like "SLUG  NAME" or informational lines.
        if slug.eq_ignore_ascii_case("slug") || slug.eq_ignore_ascii_case("model") || slug.eq_ignore_ascii_case("available") || !slug.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':')) {
            continue;
        }
        let raw_label = parts.next().map(str::trim).unwrap_or("");
        let (base, eff) = super::antigravity::strip_effort_suffix(slug);
        let base_s = base.to_string();
        if !order.contains(&base_s) {
            order.push(base_s.clone());
        }
        if !raw_label.is_empty() {
            let clean = if eff.is_some() { strip_effort_label(raw_label) } else { raw_label.to_string() };
            labels.entry(base_s.clone()).or_insert(clean);
        }
        if let Some(e) = eff {
            let list = efforts_by_base.entry(base_s).or_default();
            if !list.iter().any(|x| x == e) {
                list.push(e.to_string());
            }
        }
    }

    order
        .into_iter()
        .map(|id| {
            let label = labels.remove(&id).unwrap_or_else(|| id.clone());
            let mut effs = efforts_by_base.remove(&id).unwrap_or_default();
            effs.sort_by_key(|e| AGY_EFFORT_ORDER.iter().position(|x| x == e).unwrap_or(usize::MAX));
            let efforts = Some(effs.into_iter().map(|e| super::effort::EffortOption { id: e, desc: None }).collect());
            ModelOption {
                efforts,
                fast: Some(false),
                ..opt(&id, Some(&label), None)
            }
        })
        .collect()
}

fn antigravity_list(bin: &str) -> ModelList {
    let Some(path) = crate::proc::resolve(bin) else {
        return ModelList {
            models: Vec::new(),
            source: "Antigravity CLI".into(),
            error: Some(format!("找不到 Antigravity CLI（{bin}），请先安装或在设置中指定路径")),
        };
    };
    let cli_err = match crate::proc::command(&path.to_string_lossy())
        .arg("models")
        .env(super::antigravity::DISABLE_AUTO_UPDATE_ENV.0, super::antigravity::DISABLE_AUTO_UPDATE_ENV.1)
        .stdin(std::process::Stdio::null())
        .output()
    {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let ms = parse_agy_models(&text);
            if !ms.is_empty() {
                return ModelList { models: ms, source: "Antigravity CLI (agy models)".into(), error: None };
            }
            Some("agy models 未返回模型列表".to_string())
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Some(if err.is_empty() { format!("agy models 退出码 {:?}", o.status.code()) } else { err })
        }
        Err(e) => Some(format!("运行 agy models 失败: {e}")),
    };

    // Fallback: ask `agy acp` directly for live configOptions.
    match super::antigravity::probe_acp(bin) {
        Ok(probe) if !probe.models.is_empty() => {
            let fast = Some(probe.has_speed);
            let models = probe
                .models
                .into_iter()
                .map(|mut m| {
                    if probe.default_model.as_deref() == Some(m.id.as_str()) {
                        m.efforts = probe.efforts_for_default.clone();
                    }
                    m.fast = fast;
                    m
                })
                .collect();
            ModelList { models, source: "Antigravity ACP".into(), error: None }
        }
        Ok(_) => ModelList { models: Vec::new(), source: "Antigravity CLI".into(), error: cli_err.or_else(|| Some("未能获取 Antigravity 模型列表".into())) },
        Err(e) => ModelList { models: Vec::new(), source: "Antigravity CLI".into(), error: Some(e) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_urls_follow_base_shape() {
        assert_eq!(list_urls("https://api.x.com/v1", false), vec!["https://api.x.com/v1/models"]);
        assert_eq!(list_urls("https://open.bigmodel.cn/api/paas/v4/", false), vec!["https://open.bigmodel.cn/api/paas/v4/models"]);
        let a = list_urls("https://api.moonshot.cn/anthropic", true);
        assert_eq!(a[0], "https://api.moonshot.cn/anthropic/v1/models");
        assert!(a.contains(&"https://api.moonshot.cn/v1/models".to_string()));
        let r = list_urls("https://relay.example.com", false);
        assert_eq!(r, vec!["https://relay.example.com/models", "https://relay.example.com/v1/models"]);
    }

    #[test]
    fn parses_openai_and_anthropic_pages() {
        let (ms, more, _) = parse_page(&json!({"object":"list","data":[{"id":"a","created":1},{"id":"b","created":3}]}));
        assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert!(!more);
        let (ms, more, last) = parse_page(&json!({"data":[{"id":"claude-x","display_name":"Claude X","created_at":"2026"}],"has_more":true,"last_id":"claude-x"}));
        assert_eq!(ms[0].label, "Claude X");
        assert!(more);
        assert_eq!(last.as_deref(), Some("claude-x"));
        let (ms, ..) = parse_page(&json!([{"id":"together/m"}]));
        assert_eq!(ms[0].id, "together/m");
        let (ms, ..) = parse_page(&json!({"data":[{"id":"models/gemini-2.5-pro"}]}));
        assert_eq!(ms[0].id, "gemini-2.5-pro");
    }

    #[test]
    fn parses_codex_catalog() {
        let v = json!({"client_version":"0.1.0","models":[
            {"slug":"b","display_name":"B","priority":2,"visibility":"list","description":"bee","service_tiers":[{"id":"priority","name":"Fast"}]},
            {"slug":"h","priority":0,"visibility":"hide"},
            {"slug":"a","display_name":"A","priority":1,"visibility":"list","service_tiers":[],"additional_speed_tiers":[]}]});
        let ms = parse_codex_models(&v);
        assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(ms[1].desc.as_deref(), Some("bee"));
        assert_eq!((ms[0].fast, ms[1].fast), (Some(false), Some(true)));
        assert!(codex_fast(&json!({"additional_speed_tiers":["fast"]})));
    }

    #[test]
    fn parses_models_dev() {
        let v = json!({"anthropic":{"models":{
            "claude-opus-4-5":{"name":"Claude Opus 4.5 (latest)","release_date":"2025-11-24"},
            "claude-opus-4-5-20251101":{"name":"Claude Opus 4.5","release_date":"2025-11-24"},
            "claude-old":{"name":"Old","release_date":"2024-01-01","status":"deprecated"},
            "claude-opus-5-5":{"name":"Claude Opus 5.5","release_date":"2026-09-22"}}}});
        let ms = parse_models_dev(&v, "anthropic");
        assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["claude-opus-5-5", "claude-opus-4-5"]);
        assert_eq!(ms[1].label, "Claude Opus 4.5");
    }

    #[test]
    fn reads_claude_account_models() {
        let v = json!({
            "additionalModelOptionsCache":[{"value":"claude-mythos-5-1[1m]","label":"Mythos","description":"gated"},{"value":"x","disabled":true}],
            "modelAccessCache":[{"apiName":"claude-opus-3","entitled":true},{"apiName":"claude-no","entitled":false}]});
        let ms = claude_account_models(&v);
        assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["claude-mythos-5-1[1m]", "claude-opus-3"]);
    }

    #[test]
    fn picks_codex_provider() {
        let cfg: toml::Table = "model_provider = \"a\"\nprofile = \"p\"\n[profiles.p]\nmodel_provider = \"b\"\n[model_providers.b]\nbase_url = \"https://b/v1\"\n".parse().unwrap();
        let (id, t) = codex_provider(&cfg);
        assert_eq!(id, "b");
        assert_eq!(t.unwrap()["base_url"].as_str(), Some("https://b/v1"));
        let (id, t) = codex_provider(&toml::Table::new());
        assert_eq!(id, "openai");
        assert!(t.is_none());
    }

    #[test]
    fn local_hosts_skip_the_proxy() {
        assert!(bypass_proxy("localhost:11434"));
        assert!(bypass_proxy("127.0.0.1:1234"));
        assert!(bypass_proxy("[::1]:8080"));
        assert!(!bypass_proxy("api.openai.com"));
    }

    #[test]
    fn filters_openai_list() {
        assert!(openai_chat_model("gpt-5.1-codex"));
        assert!(openai_chat_model("o3"));
        assert!(!openai_chat_model("gpt-4o-realtime-preview"));
        assert!(!openai_chat_model("text-embedding-3-large"));
        assert!(!openai_chat_model("omni-moderation-latest"));
    }

    #[test]
    fn parses_and_groups_agy_models() {
        let out = "\
gemini-4-neon-xhigh   Gemini 4 Neon (XHigh)\n\
gemini-4-neon-high    Gemini 4 Neon (High)\n\
gemini-4-neon-medium  Gemini 4 Neon (Medium)\n\
gemini-4-neon-low     Gemini 4 Neon (Low)\n\
gemini-pro-orchestrator  Orchestrator (Carbon)\n";
        let ms = parse_agy_models(out);
        assert_eq!(ms.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["gemini-4-neon", "gemini-pro-orchestrator"]);
        assert_eq!(ms[0].label, "Gemini 4 Neon");
        let neon_effs: Vec<&str> = ms[0].efforts.as_ref().unwrap().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(neon_effs, ["low", "medium", "high", "xhigh"]);
        assert_eq!(ms[1].label, "Orchestrator (Carbon)");
        assert!(ms[1].efforts.as_ref().unwrap().is_empty());
        assert_eq!(ms[0].fast, Some(false));
    }
}
