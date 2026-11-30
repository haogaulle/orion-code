import { useEffect, useRef } from "react";
import type { Skill } from "../lib/types";
import { Loading } from "./Loading";

export const SCOPE_LABEL: Record<Skill["scope"], string> = { project: "项目", user: "用户", plugin: "插件", custom: "自定义", cli: "内置" };
export const KIND_LABEL: Record<Skill["kind"], string> = { skill: "技能", command: "命令", builtin: "内置命令" };

/** Skills matching what was typed after `/`: name prefix first, then name/description contains. */
export function filterSkills(skills: Skill[], query: string): Skill[] {
  const q = query.toLowerCase();
  if (!q) return skills;
  const score = (s: Skill) => {
    const n = s.name.toLowerCase();
    if (n.startsWith(q)) return 0;
    if (n.split(/[:\-_]/).some((part) => part.startsWith(q))) return 1;
    if (n.includes(q)) return 2;
    if (s.description.toLowerCase().includes(q)) return 3;
    return -1;
  };
  return skills
    .map((s) => [score(s), s] as const)
    .filter(([sc]) => sc >= 0)
    .sort((a, b) => a[0] - b[0])
    .map(([, s]) => s);
}

/** The `/` popup above the composer. */
export function SkillMenu({
  skills,
  shown,
  active,
  onHover,
  onPick,
  onRefresh,
}: {
  skills: Skill[] | null;
  shown: Skill[];
  active: number;
  onHover: (i: number) => void;
  onPick: (s: Skill) => void;
  onRefresh: () => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    list.current?.querySelector<HTMLElement>(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);
  return (
    <div className="skill-menu" onMouseDown={(e) => e.preventDefault()}>
      <div className="skill-menu-head">
        <span className="grow">技能与命令</span>
        <span className="muted small">↑↓ 选择 · Enter/Tab 使用 · Esc 关闭</span>
        <button type="button" className="link-btn small" onClick={onRefresh}>刷新</button>
      </div>
      <div className="skill-list" ref={list}>
        {skills === null && <Loading text="正在扫描技能目录" />}
        {skills !== null && shown.length === 0 && (
          <div className="skill-empty muted small">
            {skills.length === 0
              ? "未找到技能。支持 .claude/skills、.agents/skills、.codex/skills、.github/skills、.cursor/skills 等目录（项目内与用户目录），以及 Claude 插件和设置中的自定义目录。"
              : "没有匹配的技能"}
          </div>
        )}
        {shown.map((s, i) => (
          <button
            type="button"
            key={`${s.kind}:${s.name}:${s.path}`}
            data-i={i}
            className={`skill-item ${i === active ? "active" : ""}`}
            onMouseEnter={() => onHover(i)}
            onClick={() => onPick(s)}
            title={s.path || s.source}
          >
            <span className="skill-line">
              <span className="skill-name">/{s.name}</span>
              <span className={`skill-kind ${s.kind}`}>{KIND_LABEL[s.kind]}</span>
              <span className="skill-src ellipsis">{s.scope === "cli" ? s.source : `${SCOPE_LABEL[s.scope]} · ${s.source}`}</span>
            </span>
            {s.description && <span className="skill-desc">{s.description}</span>}
          </button>
        ))}
      </div>
    </div>
  );
}
