import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { AgentStatus, ModelOption, MotionSettings, Opener, Settings } from "../lib/types";
import { commitAgentOf } from "./CommitDialog";
import { uid } from "../lib/util";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

const MOTION_OPTIONS: [key: "shimmer" | "finale", label: string, desc: string][] = [
  ["shimmer", "流光", "状态行显示当前步骤和计时，工具卡片扫光，完成时勾号描线"],
  ["finale", "完成仪式", "token 数滚动，本轮结束时显示摘要并撒彩纸"],
];

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const { settings, setSettings } = useStore();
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
  if (!s) return null;

  const setMotion = (m: Partial<MotionSettings>) => setS({ ...s, motion: { ...s.motion, ...m } });
  const setOpener =(i: number, o: Partial<Opener>) => setS({ ...s, openers: s.openers.map((x, j) => (j === i ? { ...x, ...o } : x)) });

  const save = async () => {
    const prompt = (s.commitPrompt ?? "").trim();
    const clean = {
      ...s,
      skillDirs: (s.skillDirs ?? []).map((d) => d.trim()).filter(Boolean),
      commitModel: (s.commitModel ?? "").trim(),
      terminalShell: (s.terminalShell ?? "").trim(),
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
          <div className="field-label">工作区默认位置</div>
          <input className="input" value={s.workspaceRoot} onChange={(e) => setS({ ...s, workspaceRoot: e.target.value })} />
        </div>
        <div className="field">
          <div className="field-label">克隆仓库默认位置</div>
          <input className="input" value={s.cloneRoot} onChange={(e) => setS({ ...s, cloneRoot: e.target.value })} />
        </div>
      </div>

      <h4 className="section-title row">
        <span className="grow">AI 工具</span>
        <button className="btn sm" onClick={check}><Icon name="refresh" size={13} /> 检测</button>
      </h4>
      <div className="grid2">
        {(["claude", "codex"] as const).map((a) => {
          const st = agents?.find((x) => x.agent === a);
          const key = a === "claude" ? "claudeBin" : "codexBin";
          return (
            <div className="field" key={a}>
              <div className="field-label">{a === "claude" ? "Claude Code 命令" : "Codex 命令"}</div>
              <input className="input mono" value={s[key]} onChange={(e) => setS({ ...s, [key]: e.target.value })} />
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
          <select className="input" value={s.defaultAgent} onChange={(e) => setS({ ...s, defaultAgent: e.target.value as any })}>
            <option value="claude">Claude Code</option>
            <option value="codex">Codex</option>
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

      <h4 className="section-title row">
        <span className="grow">AI 提交信息</span>
        <button className="btn sm" disabled={defaultPrompt === null} onClick={() => setS({ ...s, commitPrompt: defaultPrompt ?? "" })}>恢复默认提示词</button>
      </h4>
      <div className="hint">在提交对话框中点「AI 生成」，所选 Agent 会以只读方式读取全部改动（含未跟踪文件）和最近的提交记录，按下方系统提示词撰写提交信息。</div>
      <div className="grid2">
        <div className="field">
          <div className="field-label">使用的 Agent</div>
          <select className="input" value={s.commitAgent ?? ""} onChange={(e) => setS({ ...s, commitAgent: e.target.value as Settings["commitAgent"], commitModel: "" })}>
            <option value="">跟随默认 Agent（{s.defaultAgent === "codex" ? "Codex" : "Claude Code"}）</option>
            <option value="claude">Claude Code</option>
            <option value="codex">Codex</option>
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
      <div className="hint">
        会话中输入 <code>/</code> 可调用技能（<code>&lt;目录&gt;/&lt;名称&gt;/SKILL.md</code>）和提示词命令（<code>&lt;目录&gt;/&lt;名称&gt;.md</code>）。已自动扫描：项目及其上级目录中的
        <code>.claude/skills</code>、<code>.claude/commands</code>、<code>.agents/skills</code>、<code>.codex/skills</code>、<code>.github/skills</code>、<code>.github/prompts</code>、<code>.cursor/skills</code>、<code>.opencode/skill</code>、<code>.gemini/commands</code>；用户目录下的
        <code>~/.claude/skills</code>、<code>~/.claude/commands</code>、<code>~/.agents/skills</code>、<code>~/.codex/skills</code>、<code>~/.codex/prompts</code>、<code>~/.copilot/skills</code>、<code>~/.cursor/skills</code>、<code>~/.config/opencode/skill</code>、<code>~/.gemini/commands</code> 及已安装的 Claude 插件。下方可补充其他目录（每行一个，支持 <code>~</code>）。
      </div>
      <textarea
        className="input mono"
        rows={3}
        style={{ width: "100%", resize: "vertical", marginTop: 6 }}
        placeholder={"~/my-skills\n/opt/team/skills"}
        value={(s.skillDirs ?? []).join("\n")}
        onChange={(e) => setS({ ...s, skillDirs: e.target.value.split("\n") })}
      />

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
    </Modal>
  );
}
