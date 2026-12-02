import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { ChangedFile, RepoOp, SessionMeta } from "../lib/types";
import { errMsg } from "../lib/util";
import { MenuItem } from "./ContextMenu";
import { confirmOk, promptDialog } from "./Dialogs";

export const OP_NAME: Record<RepoOp["kind"], string> = {
  merging: "合并",
  rebasing: "变基",
  "cherry-picking": "Cherry-pick",
  reverting: "回滚",
};

const CONFLICT_DESC: Record<string, string> = {
  UU: "双方都修改了",
  AA: "双方都新增了",
  DD: "双方都删除了",
  AU: "我方新增",
  UA: "对方新增",
  DU: "我方删除、对方修改",
  UD: "我方修改、对方删除",
};

/** What "ours" and "theirs" mean for this operation (a rebase swaps them). */
export function sides(op: RepoOp): { ours: string; theirs: string } {
  const c = op.commit ? ` ${op.commit}` : "";
  switch (op.kind) {
    case "rebasing":
      return { ours: `变基目标${op.onto ? ` ${op.onto}` : ""}`, theirs: `正在应用的提交${c}` };
    case "merging":
      return { ours: "当前分支", theirs: `合入的${op.subject ? ` ${op.subject}` : `提交${c}`}` };
    case "reverting":
      return { ours: "当前分支", theirs: `回滚${c}后的版本` };
    default:
      return { ours: "当前分支", theirs: `提交${c}` };
  }
}

export function conflictTitle(f: ChangedFile): string {
  const d = f.conflict ? CONFLICT_DESC[f.conflict] : undefined;
  return `冲突${d ? `：${d}` : ""}${f.markers ? "（文件中仍有冲突标记）" : ""}`;
}

const toast = (msg: string, kind: "success" | "error" | "info") => useStore.getState().toast(msg, kind);

/** Report where the operation stands after a step that may stop on the next conflict. */
async function reportNext(repoPath: string, done: string) {
  const next = await api.gitOpState(repoPath).catch(() => null);
  if (next && next.conflicts > 0) {
    toast(`${next.commit ? `提交 ${next.commit} ` : ""}出现新的冲突，请解决后继续${OP_NAME[next.kind]}`, "info");
  } else if (next) {
    toast(`已继续，${OP_NAME[next.kind]}仍在进行`, "info");
  } else {
    toast(done, "success");
  }
}

async function attempt(fn: () => Promise<unknown>): Promise<boolean> {
  try {
    await fn();
    return true;
  } catch (e) {
    toast(errMsg(e), "error");
    return false;
  }
}

/** Continue: confirm (or edit) the commit message, then stage the conflicts and go on. */
export async function continueOp(repoPath: string, op: RepoOp, after: () => void) {
  const name = OP_NAME[op.kind];
  const unresolved = (await api.gitStatus(repoPath).catch(() => [] as ChangedFile[])).filter((f) => f.status === "conflicted" && f.markers);
  if (unresolved.length) {
    const list = unresolved.slice(0, 8).map((f) => `  ${f.path}`).join("\n");
    toast(`还有 ${unresolved.length} 个文件含冲突标记，请先解决：\n${list}`, "error");
    return;
  }
  let message: string | null = null;
  if (op.messageEditable) {
    message = await promptDialog({
      title: `继续${name}`,
      label: op.conflicts ? `将标记 ${op.conflicts} 个冲突文件为已解决并提交，提交信息：` : "提交信息：",
      initial: op.message,
      multiline: true,
      okText: `继续${name}`,
    });
    if (message === null) return;
    if (message.trim() === op.message.trim()) message = null;
  }
  if (await attempt(() => api.gitAction(repoPath, { op: "continueOp", message }))) await reportNext(repoPath, `${name}完成`);
  after();
}

export async function skipOp(repoPath: string, op: RepoOp, after: () => void) {
  const what = op.commit ? `提交 ${op.commit}${op.subject ? `「${op.subject}」` : ""}` : "当前提交";
  if (!(await confirmOk({ title: `跳过${what}`, message: `将丢弃该提交的改动（包括已解决的冲突），继续${OP_NAME[op.kind]}后续提交。`, okText: "跳过", danger: true }))) return;
  if (await attempt(() => api.gitAction(repoPath, { op: "skipOp" }))) await reportNext(repoPath, `${OP_NAME[op.kind]}完成`);
  after();
}

export async function abortOp(repoPath: string, op: RepoOp, after: () => void) {
  const name = OP_NAME[op.kind];
  if (!(await confirmOk({ title: `中止${name}`, message: `将放弃本次${name}（包括已解决的冲突），恢复到开始前的状态。`, okText: `中止${name}`, danger: true }))) return;
  if (await attempt(() => api.gitAction(repoPath, { op: "abortOp" }))) toast(`已中止${name}`, "success");
  after();
}

export async function resolveConflict(repoPath: string, files: ChangedFile[], side: "mark" | "ours" | "theirs", after: () => void) {
  if (side === "mark") {
    const marked = files.filter((f) => f.markers);
    if (marked.length && !(await confirmOk({ title: "标记为已解决", message: `${marked.length === 1 ? marked[0].path : `${marked.length} 个文件`} 中仍有冲突标记（<<<<<<< / >>>>>>>），仍要按当前内容标记为已解决吗？`, okText: "仍然标记" }))) return;
  }
  const label = side === "mark" ? "已标记为已解决" : "已采用所选版本";
  if (await attempt(() => api.gitAction(repoPath, { op: "resolveConflict", files: files.map((f) => f.path), side }))) toast(label, "success");
  after();
}

/** Context-menu entries for a conflicted file. */
export function conflictMenu(repoPath: string, f: ChangedFile, op: RepoOp | null | undefined, after: () => void): MenuItem[] {
  if (f.status !== "conflicted") return [];
  const s = op ? sides(op) : { ours: "当前分支", theirs: "对方" };
  return [
    { label: "标记为已解决", onClick: () => resolveConflict(repoPath, [f], "mark", after) },
    { label: `采用我方（${s.ours}）`, onClick: () => resolveConflict(repoPath, [f], "ours", after) },
    { label: `采用对方（${s.theirs}）`, onClick: () => resolveConflict(repoPath, [f], "theirs", after) },
    { separator: true },
  ];
}

function opHeadline(op: RepoOp): string {
  const name = OP_NAME[op.kind];
  const step = op.total && op.total > 1 ? `（${op.step ?? "?"}/${op.total}）` : "";
  const what =
    op.kind === "merging"
      ? op.subject ? ` ${op.subject}` : op.commit ? ` ${op.commit}` : ""
      : op.commit ? ` ${op.commit}${op.subject ? ` ${op.subject}` : ""}` : "";
  const branch = op.kind === "rebasing" && op.headName ? `${op.headName} ` : "";
  return `正在${name}${step}：${branch}${what.trim()}`.replace(/：$/, "");
}

/** Prompt for an agent: resolve the conflicts in place and leave the rest to the user. */
function aiPrompt(repoPath: string, op: RepoOp, files: ChangedFile[]): string {
  const s = sides(op);
  const list = files.map((f) => `- ${f.path}${f.conflict ? `（${f.conflict}：${CONFLICT_DESC[f.conflict] ?? ""}）` : ""}`).join("\n");
  return [
    `仓库 ${repoPath} 正在进行 git ${OP_NAME[op.kind]}${op.commit ? `（当前提交 ${op.commit}${op.subject ? ` ${op.subject}` : ""}）` : ""}，以下文件有冲突：`,
    list,
    "",
    `其中「我方 / ours」是${s.ours}，「对方 / theirs」是${s.theirs}。`,
    "请阅读两侧的改动意图（可用 git log / git show / git diff 查看），在文件中合并双方的修改并删除全部冲突标记。",
    "只修改冲突文件，不要执行 git add、git commit、git rebase --continue 等命令，完成后我会在改动面板中继续操作。",
  ].join("\n");
}

/** Banner for a repository with an operation in progress: what it is, conflicts left, continue / skip / abort. */
export function OpBar({ repoPath, op, files, after, session }: { repoPath: string; op: RepoOp; files: ChangedFile[]; after: () => void; session?: SessionMeta }) {
  const name = OP_NAME[op.kind];
  const conflicted = files.filter((f) => f.status === "conflicted");
  const marked = conflicted.filter((f) => f.markers).length;
  const canSkip = op.kind !== "merging";
  const running = session?.status === "running";
  const askAi = async () => {
    if (!session) return;
    if (await attempt(() => api.sessionSend(session.id, aiPrompt(repoPath, op, conflicted)))) toast("已交给 AI 处理冲突，完成后点「继续」", "info");
  };
  return (
    <div className="op-bar">
      <div className="op-bar-title ellipsis" title={opHeadline(op)}>{opHeadline(op)}</div>
      <div className="op-bar-status small">
        {conflicted.length === 0
          ? <span className="ok">冲突已全部解决，可以继续</span>
          : marked > 0
            ? <span>{conflicted.length} 个冲突文件，{marked} 个仍有冲突标记</span>
            : <span>{conflicted.length} 个冲突文件已编辑，继续时会标记为已解决</span>}
      </div>
      <div className="op-bar-actions">
        <button className="btn xs primary" disabled={marked > 0} title={marked > 0 ? "请先解决文件中的冲突标记，或右键选择采用某一方" : `暂存冲突文件并继续${name}`} onClick={() => continueOp(repoPath, op, after)}>继续{name}</button>
        {canSkip && <button className="btn xs" title="跳过当前提交" onClick={() => skipOp(repoPath, op, after)}>跳过</button>}
        <button className="btn xs" onClick={() => abortOp(repoPath, op, after)}>中止</button>
        {session && conflicted.length > 0 && marked > 0 && (
          <button className="btn xs" disabled={running} title={running ? "会话正在运行" : "让当前会话的 Agent 解决冲突"} onClick={askAi}>交给 AI 解决</button>
        )}
      </div>
    </div>
  );
}

/** The operation in progress at `path`, refreshed with git activity; for views without scope changes. */
export function useRepoOp(path: string, hint?: string | null): [RepoOp | null, () => void] {
  const gitTick = useStore((s) => s.gitTick);
  const [op, setOp] = useState<RepoOp | null>(null);
  const [n, setN] = useState(0);
  useEffect(() => {
    let live = true;
    if (!hint) {
      setOp(null);
      return;
    }
    api.gitOpState(path).then((o) => live && setOp(o)).catch(() => live && setOp(null));
    return () => {
      live = false;
    };
  }, [path, hint, gitTick, n]);
  return [op, () => setN((x) => x + 1)];
}
