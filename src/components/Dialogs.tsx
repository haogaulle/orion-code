import { useState } from "react";
import { create } from "zustand";
import { Modal } from "./Modal";

interface ConfirmOpts {
  title: string;
  message?: string;
  danger?: boolean;
  okText?: string;
  checkbox?: string;
}
interface PromptOpts {
  title: string;
  label?: string;
  initial?: string;
  placeholder?: string;
  okText?: string;
  multiline?: boolean;
}
type Pending =
  | { type: "confirm"; opts: ConfirmOpts; resolve: (r: { ok: boolean; checked: boolean }) => void }
  | { type: "prompt"; opts: PromptOpts; resolve: (r: string | null) => void };

const useDialogs = create<{ current: Pending | null; set: (p: Pending | null) => void }>((set) => ({
  current: null,
  set: (p) => set({ current: p }),
}));

export function confirmDialog(opts: ConfirmOpts): Promise<{ ok: boolean; checked: boolean }> {
  return new Promise((resolve) => useDialogs.getState().set({ type: "confirm", opts, resolve }));
}

export async function confirmOk(opts: ConfirmOpts): Promise<boolean> {
  return (await confirmDialog(opts)).ok;
}

export function promptDialog(opts: PromptOpts): Promise<string | null> {
  return new Promise((resolve) => useDialogs.getState().set({ type: "prompt", opts, resolve }));
}

export function DialogHost() {
  const { current, set } = useDialogs();
  if (!current) return null;
  return current.type === "confirm" ? (
    <ConfirmView key={Math.random()} p={current} done={() => set(null)} />
  ) : (
    <PromptView p={current} done={() => set(null)} />
  );
}

function ConfirmView({ p, done }: { p: Extract<Pending, { type: "confirm" }>; done: () => void }) {
  const [checked, setChecked] = useState(false);
  const close = (ok: boolean) => {
    p.resolve({ ok, checked });
    done();
  };
  return (
    <Modal
      title={p.opts.title}
      onClose={() => close(false)}
      width={440}
      footer={
        <>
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
          <button className="btn primary" disabled={!v.trim()} onClick={() => close(v)}>{p.opts.okText ?? "确定"}</button>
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
          onKeyDown={(e) => e.key === "Enter" && v.trim() && close(v)}
        />
      )}
    </Modal>
  );
}
