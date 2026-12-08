import { useState } from "react";
import { api } from "../lib/api";
import type { AgentQuestion, Ask } from "../lib/types";

/** Answer of one question while it is being filled in. */
interface Draft {
  picked: string[];
  /** Typed answer ("其他"), used when non-empty. */
  typed: string;
}

const EMPTY: Draft = { picked: [], typed: "" };

function answerOf(ask: Ask, d: Draft): string[] {
  const typed = d.typed.trim();
  if (ask.multiSelect) return typed ? [...d.picked, typed] : d.picked;
  return typed ? [typed] : d.picked.slice(0, 1);
}

/**
 * Questions the agent asked mid-turn. While the turn waits, pick an option per
 * question (or type an answer) and send them; afterwards it shows what was answered.
 */
export function QuestionCard({ q, sessionId, answerable }: { q: AgentQuestion; sessionId?: string; answerable: boolean }) {
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const live = q.status === "pending" && answerable && !!sessionId;

  if (!live) {
    const note = q.status === "answered" ? null : q.async ? "未回答" : "未回答：本轮已结束";
    return (
      <div className={`question-card done ${q.status}`}>
        <div className="question-title">❓ Agent 的提问{note && <span className="muted"> · {note}</span>}</div>
        {q.questions.map((a) => {
          const ans = q.answers?.[a.id] ?? [];
          return (
            <div key={a.id} className="question-done-row">
              <div className="question-text">{a.header && <span className="question-chip">{a.header}</span>}{a.question}</div>
              {q.status === "answered" && (
                <div className="question-answer">→ {ans.length ? (a.secret ? "••••••" : ans.join("、")) : <span className="muted">（未作答）</span>}</div>
              )}
            </div>
          );
        })}
      </div>
    );
  }

  const draft = (a: Ask) => drafts[a.id] ?? EMPTY;
  const set = (a: Ask, d: Draft) => setDrafts((all) => ({ ...all, [a.id]: d }));
  const toggle = (a: Ask, label: string) => {
    const d = draft(a);
    if (a.multiSelect) {
      set(a, { ...d, picked: d.picked.includes(label) ? d.picked.filter((x) => x !== label) : [...d.picked, label] });
    } else if (a.optional && d.picked[0] === label && !d.typed.trim()) {
      set(a, EMPTY);
    } else {
      // Picking an option replaces a typed answer.
      set(a, { picked: [label], typed: "" });
    }
  };
  const ready = q.questions.every((a) => a.optional || answerOf(a, draft(a)).length > 0);
  const submit = async () => {
    if (!ready || sending || !sessionId) return;
    setSending(true);
    setError(null);
    const answers: Record<string, string[]> = {};
    for (const a of q.questions) {
      const ans = answerOf(a, draft(a));
      if (ans.length > 0 || !a.optional) answers[a.id] = ans;
    }
    try {
      await api.sessionAnswer(sessionId, q.requestId, answers);
    } catch (e) {
      setError(String(e));
      setSending(false);
    }
  };

  return (
    <div className="question-card">
      <div className="question-title">
        {q.async ? "❓ Agent 的提问" : "❓ Agent 在等你的回答"}
        {q.async && <span className="muted"> · 回答会作为消息发给 Agent</span>}
      </div>
      {q.questions.map((a) => {
        const d = draft(a);
        return (
          <div key={a.id} className="question-block">
            <div className="question-text">
              {a.header && <span className="question-chip">{a.header}</span>}
              {a.question}
              {a.multiSelect && <span className="muted">（可多选）</span>}
              {a.optional && <span className="muted">（选填）</span>}
            </div>
            {a.options.length > 0 && (
              <div className="question-options">
                {a.options.map((o) => {
                  const on = d.picked.includes(o.label) && !(!a.multiSelect && d.typed.trim());
                  return (
                    <button key={o.label} type="button" className={`question-option ${on ? "on" : ""}`} disabled={sending} onClick={() => toggle(a, o.label)}>
                      <span className="question-mark">{a.multiSelect ? (on ? "☑" : "☐") : on ? "◉" : "○"}</span>
                      <span className="question-option-body">
                        <span className="question-option-label">{o.label}</span>
                        {o.description && <span className="question-option-desc">{o.description}</span>}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
            {a.other && (
              <input
                className="input question-input"
                type={a.secret ? "password" : "text"}
                placeholder={a.options.length ? "或输入其他回答…" : a.optional ? "选填…" : "输入回答…"}
                value={d.typed}
                disabled={sending}
                onChange={(e) => set(a, { picked: a.multiSelect ? d.picked : [], typed: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    submit();
                  }
                }}
              />
            )}
          </div>
        );
      })}
      <div className="question-actions">
        {error && <span className="question-error">{error}</span>}
        <button className="btn primary sm" disabled={!ready || sending} onClick={submit}>
          {sending ? "发送中…" : "提交回答"}
        </button>
      </div>
    </div>
  );
}
