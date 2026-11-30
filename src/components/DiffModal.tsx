import { useEffect, useState } from "react";
import { create } from "zustand";
import { api } from "../lib/api";
import { errMsg } from "../lib/util";
import { DiffView } from "./DiffView";
import { Loading } from "./Loading";
import { Modal } from "./Modal";

type Req = { repo: string; file: string; hash?: string };
const useDiff = create<{ req: Req | null; set: (r: Req | null) => void }>((set) => ({ req: null, set: (req) => set({ req }) }));

/** Show a working-tree diff (or a commit's file diff when `hash` is given). */
export function showDiff(repo: string, file: string, hash?: string) {
  useDiff.getState().set({ repo, file, hash });
}

export function DiffModalHost() {
  const { req, set } = useDiff();
  const [diff, setDiff] = useState<string | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    if (!req) return;
    setDiff(null);
    setErr("");
    (req.hash ? api.gitCommitFileDiff(req.repo, req.hash, req.file) : api.gitFileDiff(req.repo, req.file))
      .then(setDiff)
      .catch((e) => setErr(errMsg(e)));
  }, [req]);
  if (!req) return null;
  return (
    <Modal title={<span className="mono">{req.file}{req.hash && <span className="muted"> @ {req.hash.slice(0, 8)}</span>}</span>} width="min(1200px, 92vw)" onClose={() => set(null)}>
      <div className="diff-modal-body">
        {err ? <div className="error-box">{err}</div> : diff === null ? <Loading text="加载差异" /> : <DiffView diff={diff} />}
      </div>
    </Modal>
  );
}
