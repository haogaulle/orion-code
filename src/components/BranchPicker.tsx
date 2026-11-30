import { useEffect, useState } from "react";
import { api } from "../lib/api";
import type { BranchList, ItemSpec } from "../lib/types";
import { BranchSelect } from "./BranchSelect";

/** Choose how a repo's worktree is created: new branch from base, or existing branch. */
export function BranchPicker({ path, value, onChange, defaultNew }: {
  /** Any worktree of the repository. */
  path: string;
  value: ItemSpec;
  onChange: (v: ItemSpec) => void;
  defaultNew: string;
}) {
  const [list, setList] = useState<BranchList | null>(null);
  useEffect(() => {
    api.gitBranches(path).then(setList).catch(() => setList({ branches: [], remotes: [] }));
  }, [path]);

  const locals = list?.branches.filter((b) => b.kind === "local") ?? [];
  const remotes = list?.branches.filter((b) => b.kind === "remote") ?? [];
  const freeLocals = locals.filter((b) => !b.isCurrent && !b.worktree);

  useEffect(() => {
    if (!list) return;
    if (value.createBranch && !value.base) onChange({ ...value, base: list.current ?? locals[0]?.name ?? "HEAD" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [list]);

  return (
    <div className="branch-picker">
      <select
        className="input sm"
        value={value.createBranch ? "new" : "existing"}
        onChange={(e) => {
          const isNew = e.target.value === "new";
          onChange({
            ...value,
            createBranch: isNew,
            branch: isNew ? defaultNew : freeLocals[0]?.name ?? remotes[0]?.name ?? "",
            base: isNew ? list?.current ?? "HEAD" : null,
          });
        }}
      >
        <option value="new">新建分支</option>
        <option value="existing">已有分支</option>
      </select>
      {value.createBranch ? (
        <>
          <input className="input sm" value={value.branch} placeholder="新分支名" onChange={(e) => onChange({ ...value, branch: e.target.value })} />
          <span className="muted">基于</span>
          <BranchSelect locals={locals} localLabel="本地分支" remotes={remotes} value={value.base ?? ""} onChange={(base) => onChange({ ...value, base })} />
        </>
      ) : (
        <BranchSelect grow locals={freeLocals} localLabel="本地分支（未被检出）" remotes={remotes} value={value.branch} placeholder="选择分支" onChange={(branch) => onChange({ ...value, branch })} />
      )}
    </div>
  );
}
