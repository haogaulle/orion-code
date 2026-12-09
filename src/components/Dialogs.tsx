import { useState } from "react";
import { create } from "zustand";
import { Modal } from "./Modal";

interface ConfirmOpts {
  title: string;
  message?: string;
  danger?: boolean;
  okText?: string;
  checkbox?: string;
  /** Several checkboxes; their states are returned in `checks` (after `checkbox`, if any). */
  checkboxes?: (string | false | undefined)[];
  /** A third button (e.g. "不保存"); choosing it resolves with `alt: true` and `ok: false`. */
  altText?: string;
}
export interface ConfirmResult {
  ok: boolean;
  checked: boolean;
  checks: boolean[];
  alt: boolean;
}
interface PromptOpts {
  title: string;
  label?: string;
  initial?: string;
  placeholder?: string;
  okText?: string;
  multiline?: boolean;
  allowEmpty?: boolean;
}
type Pending =
  | { id: number; type: "confirm"; opts: ConfirmOpts; resolve: (r: ConfirmResult) => void }
  | { id: number; type: "prompt"; opts: PromptOpts; resolve: (r: string | null) => void };

let nextId = 1;

const useDialogs = create<{ current: Pending | null; set: (p: Pending | null) => void }>((set) => ({
  current: null,
  set: (p) => set({ current: p }),
}));

export function confirmDialog(opts: ConfirmOpts): Promise<ConfirmResult> {
  return new Promise((resolve) => useDialogs.getState().set({ id: nextId++, type: "confirm", opts, resolve }));
}

export async function confirmOk(opts: ConfirmOpts): Promise<boolean> {
  return (await confirmDialog(opts)).ok;
}

export function promptDialog(opts: PromptOpts): Promise<string | null> {
  return new Promise((resolve) => useDialogs.getState().set({ id: nextId++, type: "prompt", opts, resolve }));
}

export function DialogHost() {
  const current = useDialogs((s) => s.current);
  const set = useDialogs((s) => s.set);
  if (!current) return null;
  return current.type === "confirm" ? (
    <ConfirmView key={current.id} p={current} done={() => set(null)} />
  ) : (
    <PromptView key={current.id} p={current} done={() => set(null)} />
  );
}

function ConfirmView({ p, done }: { p: Extract<Pending, { type: "confirm" }>; done: () => void }) {
  const [checked, setChecked] = useState(false);
  const boxes = p.opts.checkboxes ?? [];
  const [checks, setChecks] = useState<boolean[]>(() => boxes.map(() => false));
  const close = (ok: boolean, alt = false) => {
    p.resolve({ ok, checked, checks, alt });
    done();
  };
  return (
    <Modal
      title={p.opts.title}
      onClose={() => close(false)}
      width={440}
      footer={
        <>
          {p.opts.altText && <button className="btn" style={{ marginRight: "auto" }} onClick={() => close(false, true)}>{p.opts.altText}</button>}
          <button className="btn" onClick={() => close(false)}>取消</button>
          <button className={p.opts.danger ? "btn danger" : "btn primary"} autoFocus onClick={() => close(true)}>
            {p.opts.okText ?? "确定"}
          </button>
        </>
      }
    >
      {p.opts.message && <p className="pre-wrap">{p.opts.message}</p>}
      {p.opts.checkbox && (
        <label className="check">
          <input type="checkbox" checked={checked} onChange={(e) => setChecked(e.target.checked)} /> {p.opts.checkbox}
        </label>
      )}
      {boxes.map((label, i) =>
        label ? (
          <label key={i} className="check">
            <input type="checkbox" checked={checks[i]} onChange={(e) => setChecks(checks.map((c, j) => (j === i ? e.target.checked : c)))} /> {label}
          </label>
        ) : null,
      )}
    </Modal>
  );
}

function PromptView({ p, done }: { p: Extract<Pending, { type: "prompt" }>; done: () => void }) {
  const [v, setV] = useState(p.opts.initial ?? "");
  const close = (val: string | null) => {
    p.resolve(val);
    done();
  };
  return (
    <Modal
      title={p.opts.title}
      onClose={() => close(null)}
      width={460}
      footer={
        <>
          <button className="btn" onClick={() => close(null)}>取消</button>
          <button className="btn primary" disabled={!p.opts.allowEmpty && !v.trim()} onClick={() => close(v)}>{p.opts.okText ?? "确定"}</button>
        </>
      }
    >
      {p.opts.label && <div className="field-label">{p.opts.label}</div>}
      {p.opts.multiline ? (
        <textarea className="input" rows={5} autoFocus value={v} placeholder={p.opts.placeholder} onChange={(e) => setV(e.target.value)} />
      ) : (
        <input
          className="input"
          autoFocus
          value={v}
          placeholder={p.opts.placeholder}
          onChange={(e) => setV(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && (p.opts.allowEmpty || v.trim()) && close(v)}
        />
      )}
    </Modal>
  );
}
