import { useEffect, useMemo, useRef, useState } from "react";
import { AGENT_BIN_KEY, AGENT_EFFORT_KEY, AGENT_FAST_KEY, AGENT_KINDS, AGENT_LABEL, AGENT_MODEL_KEY } from "../lib/agents";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import { normalizeTheme, setThemePref } from "../lib/theme";
import type { AgentKind, AgentStatus, ModelOption, MotionSettings, Opener, Settings, ThemePref } from "../lib/types";
import { commitAgentOf } from "./CommitDialog";
import { defaultEffortOf, effortName, useEffortList } from "../lib/effort";
import { uid } from "../lib/util";
import { DEFAULT_FONT_SIZE, fontInstalled, fontNames } from "../lib/terminal";
import { keysOf, SHORTCUT_GROUPS } from "../lib/keys";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

/** Every shortcut of the app, grouped, with a filter over keys and descriptions. */
function ShortcutTable() {
  const [q, setQ] = useState("");
  const needle = q.trim().toLowerCase();
  const groups = SHORTCUT_GROUPS.map((g) => ({
    ...g,
    items: needle
      ? g.items.filter((it) => `${g.title} ${keysOf(it).join(" ")} ${it[2]}`.toLowerCase().includes(needle))
      : g.items,
  })).filter((g) => g.items.length > 0);
  return (
    <>
      <input className="input sm shortcut-filter" placeholder="搜索快捷键或功能" value={q} onChange={(e) => setQ(e.target.value)} />
      <div className="shortcut-groups">
        {groups.map((g) => (
          <table className="shortcut-table" key={g.id}>
            <caption>{g.title}</caption>
            <tbody>
              {g.items.map((it, i) => (
                <tr key={i}>
                  <td className="shortcut-keys">
                    {keysOf(it).map((k, j) => (
                      <span key={j}>
                        {j > 0 && <span className="muted">或</span>}
                        <kbd>{k}</kbd>
                      </span>
                    ))}
                  </td>
                  <td>{it[2]}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ))}
        {groups.length === 0 && <div className="hint">没有匹配的快捷键</div>}
      </div>
    </>
  );
}

/** Popular terminal fonts (Nerd Font builds first); only installed ones are suggested. */
const FONT_CANDIDATES = [
  "JetBrainsMono Nerd Font", "JetBrainsMono Nerd Font Mono", "CaskaydiaCove Nerd Font", "CaskaydiaCove Nerd Font Mono", "CaskaydiaMono Nerd Font",
  "MesloLGS NF", "MesloLGS Nerd Font", "Hack Nerd Font", "FiraCode Nerd Font", "FiraMono Nerd Font", "SauceCodePro Nerd Font",
  "Iosevka Nerd Font", "Iosevka Term", "UbuntuMono Nerd Font", "DejaVuSansM Nerd Font", "Maple Mono NF", "Maple Mono NF CN", "Sarasa Term SC Nerd",
  "Cascadia Code", "Cascadia Mono", "Cascadia Code NF", "Cascadia Mono NF", "JetBrains Mono", "Fira Code", "Source Code Pro", "Hack", "Consolas",
  "Sarasa Mono SC", "Sarasa Term SC", "Menlo", "SF Mono", "Monaco",
];

/** Nerd Font glyphs: branch, folder, Powerline separators, git, terminal. */
const NERD_SAMPLE = "\ue0a0 main \ue0b0 \uf07c ~/repo \ue0b1 \uf418 \ue795 ✓ 中文 0Oo1lI";

function TerminalFontFields({ s, setS }: { s: Settings; setS: (s: Settings) => void }) {
  const installed = useMemo(() => FONT_CANDIDATES.filter(fontInstalled), []);
  const first = fontNames(s.terminalFontFamily ?? "")[0];
  const ok = useMemo(() => (first ? fontInstalled(first) : null), [first]);
  const size = s.terminalFontSize || DEFAULT_FONT_SIZE;
  return (
    <>
      <div className="grid2" style={{ gridTemplateColumns: "1fr 140px" }}>
        <div className="field">
          <div className="field-label">字体</div>
          <input
            className="input mono"
            list="term-fonts"
            value={s.terminalFontFamily ?? ""}
            placeholder="留空使用内置等宽字体；可填多个，用逗号分隔"
            onChange={(e) => setS({ ...s, terminalFontFamily: e.target.value })}
          />
          <datalist id="term-fonts">
            {installed.map((f) => (
              <option key={f} value={f} />
            ))}
          </datalist>
          <div className={`hint ${ok === false ? "bad" : ok ? "ok" : ""}`}>
            {ok === null
              ? installed.some((f) => /Nerd|NF\b/.test(f))
                ? "已检测到 Nerd Font，可从下拉建议中选择"
                : "Starship、oh-my-posh、Powerlevel10k 等主题需要 Nerd Font 才能显示图标"
              : ok
                ? `✓ 已安装「${first}」`
                : `✗ 未检测到「${first}」，将依次回退到后面的字体和内置等宽字体`}
          </div>
        </div>
        <div className="field">
          <div className="field-label">字号</div>
          <input
            className="input"
            type="number"
            min={8}
            max={36}
            value={size}
            onChange={(e) => setS({ ...s, terminalFontSize: Math.max(0, Math.round(Number(e.target.value) || 0)) })}
          />
        </div>
      </div>
      <div className="term-font-preview" style={{ fontFamily: s.terminalFontFamily?.trim() ? `${fontNames(s.terminalFontFamily).map((f) => `"${f}"`).join(", ")}, var(--mono)` : "var(--mono)", fontSize: Math.min(36, Math.max(8, size)) }}>
        {NERD_SAMPLE}
      </div>
    </>
  );
}

const MOTION_OPTIONS: [key: "shimmer" | "finale", label: string, desc: string][] = [
  ["shimmer", "流光", "状态行显示当前步骤和计时，工具卡片扫光，完成时勾号描线"],
  ["finale", "完成仪式", "token 数滚动，本轮结束时显示摘要并撒彩纸"],
];

const THEME_OPTIONS: [key: ThemePref, label: string, desc: string][] = [
  ["system", "跟随系统", "自动匹配系统深浅外观"],
  ["light", "浅色", "明亮清爽的日间配色"],
  ["dark", "深色", "低眩光的暗夜配色"],
];

const LAYOUT_OPTIONS: [key: Settings["layout"], label: string, desc: string][] = [
  ["chat", "会话优先（默认）", "AI 会话为主要工作区，文件、分支、改动、终端位于可收起的右侧边栏"],
  ["tabs", "标签页", "AI 会话、文件、分支与历史、改动、终端并列为顶部标签"],
];

/** Model and reasoning effort new sessions of `agent` start with. */
function SessionDefaults({ agent, s, setS }: { agent: AgentKind; s: Settings; setS: (s: Settings) => void }) {
  const modelKey = AGENT_MODEL_KEY[agent];
  const effortKey = AGENT_EFFORT_KEY[agent];
  const fastKey = AGENT_FAST_KEY[agent];
  const label = AGENT_LABEL[agent];
  const model = (s[modelKey] ?? "").trim();
  const effort = defaultEffortOf(s, agent);
  const [models, setModels] = useState<ModelOption[]>([]);
  useEffect(() => {
    api.agentModels(agent).then((l) => setModels(l.models)).catch(() => {});
  }, [agent]);
  const { list, loading } = useEffortList(agent, model);
  const levels = list?.levels ?? [];
  const hint = loading
    ? "正在获取可用等级…"
    : list?.error
      ? `未能获取官方列表，显示内置等级：${list.error}`
      : !levels.length
        ? `该模型不支持思考强度${list?.model ? `（${list.model}）` : ""}`
        : `可用等级来自 ${list?.source}${list?.model ? ` · ${list.model}` : ""}`;
  const showFast = agent !== "antigravity" || list?.fast === true;
  return (
    <div className="grid2">
      <div className="field">
        <div className="field-label">{label} 默认模型</div>
        <input
          className="input mono"
          list={`session-models-${agent}`}
          value={s[modelKey] ?? ""}
          placeholder="留空使用 CLI 默认模型"
          onChange={(e) => setS({ ...s, [modelKey]: e.target.value })}
        />
        <datalist id={`session-models-${agent}`}>
          {models.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
        </datalist>
      </div>
      <div className="field">
        <div className="field-label">{label} 默认思考强度</div>
        <select className="input" value={effort} onChange={(e) => setS({ ...s, [effortKey]: e.target.value })}>
          {levels.map((l) => (
            <option key={l.id} value={l.id}>{effortName(l.id)}（{l.id}）{l.desc ? ` — ${l.desc}` : ""}</option>
          ))}
          {!levels.some((l) => l.id === effort) && <option value={effort}>{effortName(effort)}（{effort}）· 该模型未列出</option>}
        </select>
        <div className="hint">{hint}</div>
      </div>
      {showFast && (
        <label className="check-row">
          <input type="checkbox" checked={!!s[fastKey]} onChange={(e) => setS({ ...s, [fastKey]: e.target.checked })} />
          <span>
            {label} 新会话默认开启快速模式
            <span className="hint">
              {agent === "claude"
                ? "传入 fastMode 设置（同 CLI 的 /fast）：输出更快，按更高单价计费；需模型与账户支持"
                : agent === "antigravity"
                  ? "开启 Antigravity 快速响应模式；需模型与 CLI 支持"
                  : "传入 service_tier=\"fast\"（同 CLI 的 /fast）：约 2 倍速度，消耗更多用量；需模型支持"}
              {list?.fast === false ? `。当前默认模型${list.model ? `（${list.model}）` : ""}不支持` : ""}
            </span>
          </span>
        </label>
      )}
    </div>
  );
}

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const settings = useStore((s) => s.settings);
  const setSettings = useStore((s) => s.setSettings);
  const [s, setS] = useState<Settings | null>(settings);
  const [agents, setAgents] = useState<AgentStatus[] | null>(null);
  const [defaultPrompt, setDefaultPrompt] = useState<string | null>(null);
  const [models, setModels] = useState<ModelOption[]>([]);
  const commitAgent = commitAgentOf(s);

  const check = () => {
    setAgents(null);
    api.agentsCheck().then(setAgents).catch(() => setAgents([]));
  };
  useEffect(check, []);
  useEffect(() => {
    api
      .commitMessageDefaultPrompt()
      .then((d) => {
        setDefaultPrompt(d);
        // Show the built-in prompt for editing when none is set.
        setS((prev) => (prev && !prev.commitPrompt?.trim() ? { ...prev, commitPrompt: d } : prev));
      })
      .catch(() => setDefaultPrompt(""));
  }, []);
  useEffect(() => {
    setModels([]);
    api.agentModels(commitAgent).then((l) => setModels(l.models)).catch(() => {});
  }, [commitAgent]);
  // Live-preview the selected theme in the dialog (including the native window titlebar); revert on cancel.
  const previewedRef = useRef(false);
  const draftTheme = s?.theme;
  useEffect(() => {
    if (draftTheme === undefined) return;
    const clean = normalizeTheme(draftTheme);
    if (!previewedRef.current && clean === normalizeTheme(useStore.getState().settings?.theme)) return;
    previewedRef.current = true;
    setThemePref(clean, false);
    api.windowSetTheme(clean).catch(() => {});
  }, [draftTheme]);
  useEffect(
    () => () => {
      if (!previewedRef.current) return;
      const persisted = normalizeTheme(useStore.getState().settings?.theme);
      setThemePref(persisted);
      api.windowSetTheme(persisted).catch(() => {});
    },
    [],
  );
  if (!s) return null;

  const setMotion = (m: Partial<MotionSettings>) => setS({ ...s, motion: { ...s.motion, ...m } });
  const setOpener =(i: number, o: Partial<Opener>) => setS({ ...s, openers: s.openers.map((x, j) => (j === i ? { ...x, ...o } : x)) });

  const save = async () => {
    const prompt = (s.commitPrompt ?? "").trim();
    const clean: Settings = {
      ...s,
      theme: normalizeTheme(s.theme),
      skillDirs: (s.skillDirs ?? []).map((d) => d.trim()).filter(Boolean),
      commitModel: (s.commitModel ?? "").trim(),
      claudeModel: (s.claudeModel ?? "").trim(),
      codexModel: (s.codexModel ?? "").trim(),
      antigravityModel: (s.antigravityModel ?? "").trim(),
      terminalShell: (s.terminalShell ?? "").trim(),
      terminalFontFamily: (s.terminalFontFamily ?? "").trim(),
      terminalFontSize: s.terminalFontSize && s.terminalFontSize !== DEFAULT_FONT_SIZE ? Math.min(36, Math.max(8, s.terminalFontSize)) : 0,
      // Unchanged built-in prompt is stored as "" so later app versions can improve it.
      commitPrompt: prompt === (defaultPrompt ?? "").trim() ? "" : s.commitPrompt,
    };
    const r = await run(() => api.settingsUpdate(clean), "设置已保存");
    if (r) {
      setSettings(r);
      onClose();
    }
  };

  return (
    <Modal
      title="设置"
      width={720}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>取消</button>
          <button className="btn primary" onClick={save}>保存</button>
        </>
      }
    >
      <h4 className="section-title">目录</h4>
      <div className="grid2">
        <div className="field">
          <div className="field-label">克隆仓库默认位置</div>
          <input className="input" value={s.cloneRoot} onChange={(e) => setS({ ...s, cloneRoot: e.target.value })} />
        </div>
      </div>

      <h4 className="section-title">外观主题</h4>
      <div className="theme-options">
        {THEME_OPTIONS.map(([key, label, desc]) => {
          const active = normalizeTheme(s.theme) === key;
          return (
            <label key={key} className={`theme-option ${active ? "on" : ""}`}>
              <input type="radio" name="theme" checked={active} onChange={() => setS({ ...s, theme: key })} />
              <span className={`theme-sketch ts-${key}`} aria-hidden>
                <i />
                <i />
              </span>
              <span>
                {label}
                <span className="hint">{desc}</span>
              </span>
            </label>
          );
        })}
      </div>

      <h4 className="section-title">工作面板布局</h4>
      <div className="layout-options">
        {LAYOUT_OPTIONS.map(([key, label, desc]) => (
          <label key={key} className={`layout-option ${(s.layout ?? "chat") === key ? "on" : ""}`}>
            <input type="radio" name="layout" checked={(s.layout ?? "chat") === key} onChange={() => setS({ ...s, layout: key })} />
            <span className={`layout-sketch ls-${key}`} aria-hidden>
              <i />
              <i />
            </span>
            <span>
              {label}
              <span className="hint">{desc}</span>
            </span>
          </label>
        ))}
      </div>

      <h4 className="section-title row">
        <span className="grow">AI 工具</span>
        <button className="btn sm" onClick={check}><Icon name="refresh" size={13} /> 检测</button>
      </h4>
      <div className="grid2">
        {AGENT_KINDS.map((a) => {
          const st = agents?.find((x) => x.agent === a);
          const key = AGENT_BIN_KEY[a];
          return (
            <div className="field" key={a}>
              <div className="field-label">{AGENT_LABEL[a]} 命令</div>
              <input className="input mono" value={s[key] ?? ""} onChange={(e) => setS({ ...s, [key]: e.target.value })} />
              <div className={`hint ${st?.path ? "ok" : "bad"}`}>
                {agents === null ? "检测中…" : st?.path ? `✓ ${st.version ?? ""} — ${st.path}` : "✗ 未找到，请安装或填写完整路径"}
              </div>
            </div>
          );
        })}
      </div>
      <div className="grid2">
        <div className="field">
          <div className="field-label">默认 Agent</div>
          <select className="input" value={s.defaultAgent} onChange={(e) => setS({ ...s, defaultAgent: e.target.value as AgentKind })}>
            {AGENT_KINDS.map((a) => <option key={a} value={a}>{AGENT_LABEL[a]}</option>)}
          </select>
        </div>
        <div className="field">
          <div className="field-label">默认权限</div>
          <select className="input" value={s.defaultAccess} onChange={(e) => setS({ ...s, defaultAccess: e.target.value as any })}>
            <option value="readonly">只读 / 规划</option>
            <option value="edit">可编辑文件</option>
            <option value="full">完全访问（跳过所有确认）</option>
          </select>
        </div>
      </div>

      <h4 className="section-title">新会话默认值</h4>
      <div className="hint">新建 AI 会话时使用的模型和思考强度，会话中可随时修改。每个会话都会明确传入思考强度，可选等级取自各 CLI 的官方模型信息。</div>
      {AGENT_KINDS.map((a) => <SessionDefaults key={a} agent={a} s={s} setS={setS} />)}

      <h4 className="section-title">终端</h4>
      <div className="field">
        <div className="field-label">Shell 程序</div>
        <input
          className="input mono"
          value={s.terminalShell ?? ""}
          placeholder={navigator.userAgent.includes("Windows") ? "留空自动选择：pwsh（PowerShell 7）或 powershell" : "留空使用 $SHELL（登录模式）"}
          onChange={(e) => setS({ ...s, terminalShell: e.target.value })}
        />
        <div className="hint">程序名或完整路径，可附带参数，例如 <span className="mono">cmd.exe</span>、<span className="mono">C:/Program Files/Git/bin/bash.exe --login</span>。对之后新开的终端生效。</div>
      </div>
      <TerminalFontFields s={s} setS={setS} />

      <h4 className="section-title row">
        <span className="grow">AI 提交信息</span>
        <button className="btn sm" disabled={defaultPrompt === null} onClick={() => setS({ ...s, commitPrompt: defaultPrompt ?? "" })}>恢复默认提示词</button>
      </h4>
      <div className="hint">在提交对话框中点「AI 生成」，所选 Agent 会以只读方式读取全部改动（含未跟踪文件）和最近的提交记录，按下方系统提示词撰写提交信息。</div>
      <div className="grid2">
        <div className="field">
          <div className="field-label">使用的 Agent</div>
          <select className="input" value={s.commitAgent ?? ""} onChange={(e) => setS({ ...s, commitAgent: e.target.value as Settings["commitAgent"], commitModel: "" })}>
            <option value="">跟随默认 Agent（{AGENT_LABEL[s.defaultAgent] ?? "Claude Code"}）</option>
            {AGENT_KINDS.map((a) => <option key={a} value={a}>{AGENT_LABEL[a]}</option>)}
          </select>
        </div>
        <div className="field">
          <div className="field-label">模型</div>
          <input
            className="input mono"
            list="commit-models"
            value={s.commitModel ?? ""}
            placeholder="留空使用 CLI 默认模型"
            onChange={(e) => setS({ ...s, commitModel: e.target.value })}
          />
          <datalist id="commit-models">
            {models.map((m) => <option key={m.id} value={m.id}>{m.label}</option>)}
          </datalist>
        </div>
      </div>
      <div className="field">
        <div className="field-label">系统提示词</div>
        <textarea
          className="input mono"
          rows={9}
          style={{ width: "100%", resize: "vertical" }}
          value={s.commitPrompt ?? ""}
          placeholder={defaultPrompt === null ? "加载中…" : "留空使用内置提示词"}
          onChange={(e) => setS({ ...s, commitPrompt: e.target.value })}
        />
        <div className="hint">改动内容（diff、文件状态、最近 10 条提交标题）会自动附在提示词之后，无需在此引用。</div>
      </div>

      <h4 className="section-title">会话动效</h4>
      <label className="check-row master">
        <input type="checkbox" checked={s.motion.enabled} onChange={(e) => setMotion({ enabled: e.target.checked })} />
        <span>
          开启会话动效
          <span className="hint">关闭后 AI 会话恢复为静态显示。系统开启“减少动态效果”时，动画会自动停用。</span>
        </span>
      </label>
      <div className={`check-group ${s.motion.enabled ? "" : "disabled"}`}>
        {MOTION_OPTIONS.map(([key, label, desc]) => (
          <label className="check-row" key={key}>
            <input type="checkbox" disabled={!s.motion.enabled} checked={s.motion[key]} onChange={(e) => setMotion({ [key]: e.target.checked })} />
            <span>
              {label}
              <span className="hint">{desc}</span>
            </span>
          </label>
        ))}
      </div>

      <h4 className="section-title">技能目录</h4>
      <label className="check-row">
        <input type="checkbox" checked={s.managedSkills} onChange={(e) => setS({ ...s, managedSkills: e.target.checked })} />
        <span>
          由 OC 独立管理技能
          <span className="hint">开启后，所有会话的 / 菜单和命令展开只使用 OC 技能库。关闭后恢复原有来源，两边的文件都保留。</span>
        </span>
      </label>
      {s.managedSkills ? (
        <>
          <div className="hint">
            将技能放入 <code>skills/名称/SKILL.md</code>，提示词命令放入 <code>commands/名称.md</code>。
            保存设置后，从下一轮对话开始生效。部分 CLI 仍可能自行加载本机技能。
          </div>
          <button className="btn sm" onClick={() => run(() => api.openSkillLibrary())}>打开 OC 技能库</button>
        </>
      ) : (
        <>
          <div className="hint">
            会话中输入 <code>/</code> 可调用技能（<code>&lt;目录&gt;/&lt;名称&gt;/SKILL.md</code>）和提示词命令（<code>&lt;目录&gt;/&lt;名称&gt;.md</code>）。已自动扫描：项目及其上级目录中的
            <code>.claude/skills</code>、<code>.claude/commands</code>、<code>.agents/skills</code>、<code>.codex/skills</code>、<code>.github/skills</code>、<code>.github/prompts</code>、<code>.cursor/skills</code>、<code>.opencode/skill</code>、<code>.gemini/commands</code>；用户目录下的
            <code>~/.claude/skills</code>、<code>~/.claude/commands</code>、<code>~/.agents/skills</code>、<code>~/.codex/skills</code>、<code>~/.codex/prompts</code>、<code>~/.copilot/skills</code>、<code>~/.cursor/skills</code>、<code>~/.config/opencode/skill</code>、<code>~/.gemini/commands</code>、<code>~/.gemini/config/skills</code> 及已安装的 Claude / Antigravity 插件。下方可补充其他目录（每行一个，支持 <code>~</code>）。
          </div>
          <textarea
            className="input mono"
            rows={3}
            style={{ width: "100%", resize: "vertical", marginTop: 6 }}
            placeholder={"~/my-skills\n/opt/team/skills"}
            value={(s.skillDirs ?? []).join("\n")}
            onChange={(e) => setS({ ...s, skillDirs: e.target.value.split("\n") })}
          />
        </>
      )}

      <h4 className="section-title row">
        <span className="grow">打开方式</span>
        <button className="btn sm" onClick={() => setS({ ...s, openers: [...s.openers, { id: uid(), name: "新打开方式", program: "", args: ["{path}"] }] })}>
          <Icon name="plus" size={13} /> 添加
        </button>
      </h4>
      <div className="hint">参数中的 <code>{"{path}"}</code> 会替换为仓库/工作区路径。VS Code 打开工作区时会使用生成的 .code-workspace 文件。</div>
      <div className="openers">
        {s.openers.map((o, i) => (
          <div className="opener-row" key={o.id}>
            <input className="input sm" style={{ width: 120 }} value={o.name} onChange={(e) => setOpener(i, { name: e.target.value })} />
            <input className="input sm mono" style={{ width: 160 }} value={o.program} placeholder="程序" onChange={(e) => setOpener(i, { program: e.target.value })} />
            <input
              className="input sm mono grow"
              value={o.args.join(" ")}
              placeholder="参数（空格分隔）"
              onChange={(e) => setOpener(i, { args: e.target.value.split(" ").filter((x, j, arr) => x !== "" || j === arr.length - 1) })}
            />
            <button className="icon-btn" title="删除" onClick={() => setS({ ...s, openers: s.openers.filter((_, j) => j !== i) })}>
              <Icon name="trash" size={14} />
            </button>
          </div>
        ))}
      </div>

      <h4 className="section-title">快捷键</h4>
      <ShortcutTable />
    </Modal>
  );
}
