//! Search AI sessions within a scope by title and transcript content.

use crate::agent::same_scope;
use crate::store::{Scope, SessionMeta, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

const SNIPPET_BEFORE_CHARS: usize = 18;
const SNIPPET_MAX_CHARS: usize = 84;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchHit {
    pub id: String,
    /// True when the session title itself matches all query terms.
    pub title_match: bool,
    /// Short single-line excerpt around the best matching transcript content, if any.
    pub snippet: Option<String>,
}

/// Lightweight view of a transcript JSONL record for searching; ignores heavy fields
/// like `stats`, `tool.input`, and `tool.output`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    tool: Option<SearchTool>,
    #[serde(default)]
    attachments: Vec<SearchAttachment>,
    #[serde(default)]
    question: Option<SearchQuestion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchTool {
    #[serde(default)]
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchAttachment {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchQuestion {
    #[serde(default)]
    questions: Vec<SearchAsk>,
    #[serde(default)]
    answers: Option<HashMap<String, Vec<String>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchAsk {
    #[serde(default)]
    header: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    options: Vec<SearchAskOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchAskOption {
    #[serde(default)]
    label: String,
    #[serde(default)]
    description: String,
}

/// Search sessions belonging to `scope` by title and transcript content.
///
/// Query matching is case-insensitive and splits on whitespace: every term must
/// appear in the session's title and/or transcript content. Results are ordered
/// with title matches first, then by `updated_at` descending.
pub fn search(store: &Store, scope: &Scope, query: &str) -> Vec<SessionSearchHit> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return vec![];
    }
    let full_lower = collapse_ws(&trimmed.to_lowercase());
    let terms: Vec<&str> = full_lower.split_whitespace().collect();
    if terms.is_empty() {
        return vec![];
    }

    let mut sessions: Vec<SessionMeta> = store.read(|d| {
        d.sessions
            .iter()
            .filter(|s| same_scope(&s.scope, scope))
            .cloned()
            .collect()
    });
    sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    let mut hits: Vec<SessionSearchHit> = Vec::new();
    for meta in &sessions {
        if let Some(hit) = match_session(store, meta, &full_lower, &terms) {
            hits.push(hit);
        }
    }
    // Title matches first, keeping recency (`updated_at` desc) within each group.
    hits.sort_by(|a, b| b.title_match.cmp(&a.title_match));
    hits
}

fn match_session(
    store: &Store,
    meta: &SessionMeta,
    full_lower: &str,
    terms: &[&str],
) -> Option<SessionSearchHit> {
    let title_lower = meta.title.to_lowercase();
    let mut matched = vec![false; terms.len()];
    for (i, t) in terms.iter().enumerate() {
        if title_lower.contains(t) {
            matched[i] = true;
        }
    }
    let title_match = matched.iter().all(|&m| m);
    if title_match {
        return Some(SessionSearchHit {
            id: meta.id.clone(),
            title_match: true,
            snippet: None,
        });
    }

    struct Matcher<'a> {
        full_lower: &'a str,
        terms: &'a [&'a str],
        title_matched: Vec<bool>,
        matched: Vec<bool>,
        // (match_quality, source_priority, raw_text, focus_needle_lower)
        // match_quality: 0 = full phrase, 1 = all terms in same segment, 2 = at least one term.
        // source_priority: 0 = user/assistant, 1 = question/answer, 2 = reasoning/notice, 3 = tool/files.
        best: Option<(u8, u8, String, String)>,
    }

    impl<'a> Matcher<'a> {
        fn inspect(&mut self, priority: u8, text: &str) {
            if text.trim().is_empty() {
                return;
            }
            let lower = text.to_lowercase();
            let mut any = false;
            let mut all_here = true;
            let mut first_non_title_term: Option<&str> = None;
            let mut first_term: Option<&str> = None;

            for (i, t) in self.terms.iter().enumerate() {
                if lower.contains(t) {
                    self.matched[i] = true;
                    any = true;
                    if first_term.is_none() {
                        first_term = Some(*t);
                    }
                    if !self.title_matched[i] && first_non_title_term.is_none() {
                        first_non_title_term = Some(*t);
                    }
                } else {
                    all_here = false;
                }
            }
            if !any {
                return;
            }

            let (quality, needle) = if self.terms.len() > 1 && collapse_ws(&lower).contains(self.full_lower) {
                (0u8, self.full_lower)
            } else if all_here {
                (
                    if self.terms.len() == 1 { 0u8 } else { 1u8 },
                    first_non_title_term.or(first_term).unwrap_or(self.full_lower),
                )
            } else {
                (2u8, first_non_title_term.or(first_term).unwrap_or(self.full_lower))
            };

            let is_better = match &self.best {
                None => true,
                Some((bq, bp, _, _)) => (quality, priority) < (*bq, *bp),
            };
            if is_better {
                self.best = Some((quality, priority, text.to_string(), needle.to_string()));
            }
        }

        fn all_matched(&self) -> bool {
            self.matched.iter().all(|&m| m)
        }
    }

    let mut m = Matcher {
        full_lower,
        terms,
        title_matched: matched.clone(),
        matched,
        best: None,
    };

    for item in read_search_items(store, &meta.id) {
        match item.kind.as_str() {
            "user" | "assistant" => {
                if let Some(t) = item.text.as_deref() {
                    m.inspect(0, t);
                }
                for att in &item.attachments {
                    m.inspect(3, &att.name);
                }
            }
            "question" => {
                if let Some(q) = &item.question {
                    for ask in &q.questions {
                        if !ask.header.is_empty() {
                            m.inspect(1, &ask.header);
                        }
                        m.inspect(1, &ask.question);
                        for opt in &ask.options {
                            m.inspect(1, &opt.label);
                            if !opt.description.is_empty() {
                                m.inspect(1, &opt.description);
                            }
                        }
                    }
                    if let Some(answers) = &q.answers {
                        for vals in answers.values() {
                            for v in vals {
                                m.inspect(1, v);
                            }
                        }
                    }
                }
            }
            "reasoning" | "notice" => {
                if let Some(t) = item.text.as_deref() {
                    m.inspect(2, t);
                }
            }
            "tool" => {
                if let Some(tool) = &item.tool {
                    m.inspect(3, &tool.title);
                    m.inspect(3, &tool.name);
                    for f in &tool.files {
                        m.inspect(3, f);
                    }
                }
            }
            _ => {}
        }

        if m.all_matched() && matches!(m.best, Some((0, 0, _, _))) {
            break;
        }
    }

    // Also inspect touched file paths tracked on session metadata.
    if !(m.all_matched() && m.best.is_some()) {
        for f in &meta.files {
            m.inspect(3, &f.path);
        }
    }

    if !m.all_matched() {
        return None;
    }

    let snippet = m.best.map(|(_, _, text, needle)| make_snippet(&text, &needle));
    Some(SessionSearchHit {
        id: meta.id.clone(),
        title_match: false,
        snippet,
    })
}

/// Replay a transcript JSONL into its final deduplicated `SearchItem`s (matching `Store::read_transcript`).
fn read_search_items(store: &Store, session_id: &str) -> Vec<SearchItem> {
    let Ok(text) = fs::read_to_string(store.transcript_path(session_id)) else {
        return vec![];
    };
    let mut order: Vec<SearchItem> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for line in text.lines() {
        let Ok(item) = serde_json::from_str::<SearchItem>(line) else { continue };
        if item.id.is_empty() {
            order.push(item);
        } else if let Some(&i) = index.get(&item.id) {
            order[i] = item;
        } else {
            index.insert(item.id.clone(), order.len());
            order.push(item);
        }
    }
    order
}

/// Collapse runs of whitespace (including newlines/tabs) into single spaces and trim ends.
fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(512));
    let mut prev_ws = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Find the case-insensitive match position of `needle_lower` inside `text`, returning
/// `(start_char_index, end_char_index)` in `text` (safe for all Unicode case mappings).
fn find_ci_char_range(text: &str, needle_lower: &str) -> Option<(usize, usize)> {
    if needle_lower.is_empty() {
        return None;
    }
    let mut lower = String::with_capacity(text.len());
    let mut byte_to_char: Vec<usize> = Vec::with_capacity(text.len());
    for (ci, ch) in text.chars().enumerate() {
        for lc in ch.to_lowercase() {
            let before = lower.len();
            lower.push(lc);
            let added = lower.len() - before;
            for _ in 0..added {
                byte_to_char.push(ci);
            }
        }
    }
    let byte_pos = lower.find(needle_lower)?;
    let end_byte = byte_pos + needle_lower.len();
    let start_char = byte_to_char[byte_pos];
    let end_char = if end_byte < byte_to_char.len() {
        byte_to_char[end_byte]
    } else {
        text.chars().count()
    };
    Some((start_char, end_char.max(start_char + 1)))
}

/// Build a concise single-line snippet centered around the first match of `needle_lower`.
fn make_snippet(text: &str, needle_lower: &str) -> String {
    let clean = collapse_ws(text);
    let chars: Vec<char> = clean.chars().collect();
    let total = chars.len();
    if total == 0 {
        return String::new();
    }
    let start_char = find_ci_char_range(&clean, needle_lower).map(|(s, _)| s).unwrap_or(0);
    let mut win_start = start_char.saturating_sub(SNIPPET_BEFORE_CHARS);
    let win_end = (win_start + SNIPPET_MAX_CHARS).min(total);
    if win_end == total && total > SNIPPET_MAX_CHARS {
        win_start = total - SNIPPET_MAX_CHARS;
    }
    let mut out = String::new();
    if win_start > 0 {
        out.push('…');
    }
    for &ch in &chars[win_start..win_end] {
        out.push(ch);
    }
    if win_end < total {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::item::{Item, ToolCall};
    use crate::store::TouchedFile;
    use serde_json::json;

    fn temp_store(tag: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("orion-search-test-{tag}-{}", uuid::Uuid::new_v4().simple()));
        let store = Store::load(dir.clone()).unwrap();
        (store, dir)
    }

    fn mk_session(id: &str, title: &str, scope: Scope, updated_at: i64) -> SessionMeta {
        SessionMeta {
            id: id.into(),
            title: title.into(),
            agent: "claude".into(),
            scope,
            cwd: "/repo".into(),
            agent_session_id: None,
            model: None,
            active_model: None,
            effort: None,
            fast: None,
            fast_state: None,
            access: "edit".into(),
            created_at: updated_at,
            updated_at,
            status: "idle".into(),
            files: vec![],
            turns: 1,
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
            unread: false,
            waiting: false,
            extra_scopes: vec![],
        }
    }

    #[test]
    fn search_matches_title_and_content_and_prioritizes_title() {
        let (store, dir) = temp_store("title-content");
        let scope = Scope::Repo("r1".into());
        let other = Scope::Repo("r2".into());

        store
            .write(|d| {
                d.sessions.push(mk_session("s1", "修复登录刷新", scope.clone(), 100));
                d.sessions.push(mk_session("s2", "优化构建速度", scope.clone(), 300));
                d.sessions.push(mk_session("s3", "无关会话", scope.clone(), 200));
                d.sessions.push(mk_session("s4", "修复登录刷新", other.clone(), 500));
                Ok(())
            })
            .unwrap();

        // s2 mentions "登录刷新" inside an assistant message (newer than s1).
        let msg = serde_json::to_value(Item::text("m1", "assistant", "我们在认证模块中实现了登录刷新逻辑")).unwrap();
        store.append_transcript("s2", &msg).unwrap();

        let hits = search(&store, &scope, "登录刷新");
        assert_eq!(hits.len(), 2);
        // Title match (s1) comes before content-only match (s2), and other scope (s4) is excluded.
        assert_eq!(hits[0].id, "s1");
        assert!(hits[0].title_match);
        assert!(hits[0].snippet.is_none());

        assert_eq!(hits[1].id, "s2");
        assert!(!hits[1].title_match);
        assert!(hits[1].snippet.as_deref().unwrap().contains("登录刷新"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_supports_multi_term_across_title_and_content() {
        let (store, dir) = temp_store("multi-term");
        let scope = Scope::Repo("r1".into());
        store
            .write(|d| {
                d.sessions.push(mk_session("s1", "Auth 模块重构", scope.clone(), 100));
                d.sessions.push(mk_session("s2", "仅标题含 Auth", scope.clone(), 200));
                Ok(())
            })
            .unwrap();

        let msg = serde_json::to_value(Item::text("m1", "user", "请帮我检查 token refresh 的超时处理")).unwrap();
        store.append_transcript("s1", &msg).unwrap();

        let hits = search(&store, &scope, "auth REFRESH");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "s1");
        assert!(!hits[0].title_match);
        assert!(hits[0].snippet.as_deref().unwrap().contains("refresh"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_replays_updated_items_and_ignores_tool_output_noise() {
        let (store, dir) = temp_store("replay-tool");
        let scope = Scope::Repo("r1".into());
        store
            .write(|d| {
                let mut s2 = mk_session("s2", "改动文件测试", scope.clone(), 200);
                s2.files.push(TouchedFile { path: "/repo/src/special_widget.tsx".into(), kind: "edit".into(), updated_at: 200 });
                d.sessions.push(mk_session("s1", "流式更新测试", scope.clone(), 100));
                d.sessions.push(s2);
                Ok(())
            })
            .unwrap();

        // Streaming update replaces m1 text; tool.output noise should not match.
        store.append_transcript("s1", &serde_json::to_value(Item::text("m1", "assistant", "旧草稿关键词")).unwrap()).unwrap();
        store.append_transcript("s1", &serde_json::to_value(Item::text("m1", "assistant", "最终回复内容")).unwrap()).unwrap();
        let tool_item = Item {
            tool: Some(ToolCall {
                name: "Read".into(),
                title: "src/main.rs".into(),
                input: json!({ "file_path": "src/main.rs" }),
                output: Some("NOISY_FILE_CONTENT_TOKEN".into()),
                status: "ok".into(),
                files: vec![],
            }),
            ..Item::new("t1", "tool")
        };
        store.append_transcript("s1", &serde_json::to_value(tool_item).unwrap()).unwrap();

        assert!(search(&store, &scope, "旧草稿关键词").is_empty());
        assert_eq!(search(&store, &scope, "最终回复").len(), 1);
        assert!(search(&store, &scope, "NOISY_FILE_CONTENT_TOKEN").is_empty());
        // Tool title and touched file paths are searchable.
        assert_eq!(search(&store, &scope, "main.rs").len(), 1);
        assert_eq!(search(&store, &scope, "special_widget").len(), 1);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn snippet_handles_unicode_and_special_case_folding() {
        // Turkish capital dotted I expands in byte length when lowercased.
        let text = "前缀文本 İstanbul 的配置项\n需要检查   TokenRefresh   状态以及后续的大量说明文字以便测试截断效果";
        let snippet = make_snippet(text, "tokenrefresh");
        assert!(snippet.contains("TokenRefresh"));
        assert!(!snippet.contains('\n'));
        assert!(snippet.starts_with('…') || snippet.starts_with("前缀"));

        let cjk = "这是一段很长的中文对话内容，里面讨论了如何实现自动收起超过十个会话并且支持按标题和内容搜索的功能细节。";
        let s2 = make_snippet(cjk, "自动收起");
        assert!(s2.contains("自动收起"));
    }
}
