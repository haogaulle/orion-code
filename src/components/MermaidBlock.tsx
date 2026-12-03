import { useEffect, useState, useSyncExternalStore } from "react";
import { Icon } from "./Icon";
import { Modal } from "./Modal";
import { useStore } from "../lib/store";
import { errMsg } from "../lib/util";

type Mermaid = typeof import("mermaid").default;

/** mermaid is large: load it only when a diagram is first shown. */
let loading: Promise<Mermaid> | null = null;
const loadMermaid = () => (loading ??= import("mermaid").then((m) => m.default));

/** mermaid.render touches shared state, so renders run one at a time. */
let queue: Promise<unknown> = Promise.resolve();
let seq = 0;
const cache = new Map<string, { svg: string } | { error: string }>();

function renderDiagram(code: string, dark: boolean): Promise<{ svg: string } | { error: string }> {
  const key = `${dark ? "d" : "l"}\n${code}`;
  const hit = cache.get(key);
  if (hit) return Promise.resolve(hit);
  const job = queue.then(async () => {
    const mermaid = await loadMermaid();
    mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: dark ? "dark" : "default", fontFamily: "inherit" });
    const id = `orion-mermaid-${++seq}`;
    let result: { svg: string } | { error: string };
    try {
      const { svg } = await mermaid.render(id, code);
      result = { svg };
    } catch (e) {
      result = { error: errMsg(e) };
    } finally {
      // A failed render can leave its scratch element in the page.
      document.getElementById(id)?.remove();
      document.getElementById(`d${id}`)?.remove();
    }
    if (cache.size > 200) cache.delete(cache.keys().next().value!);
    cache.set(key, result);
    return result;
  });
  queue = job.catch(() => undefined);
  return job;
}

const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
const subscribeDark = (cb: () => void) => {
  darkQuery.addEventListener("change", cb);
  return () => darkQuery.removeEventListener("change", cb);
};
const useDark = () => useSyncExternalStore(subscribeDark, () => darkQuery.matches);

/**
 * A ```mermaid fence shown as a diagram, with a switch to its source.
 * `complete` is false while the fence is still streaming in: show the source until it closes.
 */
export function MermaidBlock({ code, complete }: { code: string; complete: boolean }) {
  const dark = useDark();
  const [showSource, setShowSource] = useState(false);
  const [zoom, setZoom] = useState(false);
  const [state, setState] = useState<{ svg: string } | { error: string } | null>(null);

  useEffect(() => {
    if (!complete || !code.trim()) return;
    let live = true;
    renderDiagram(code, dark).then((r) => live && setState(r));
    return () => {
      live = false;
    };
  }, [code, complete, dark]);

  const copy = () =>
    navigator.clipboard.writeText(code).then(
      () => useStore.getState().toast("已复制 Mermaid 源码"),
      (e) => useStore.getState().toast(`复制失败：${errMsg(e)}`, "error"),
    );

  const ready = complete && state && "svg" in state;
  const failed = complete && state && "error" in state;
  const source = showSource || !ready;

  return (
    <div className="md-mermaid">
      <div className="md-mermaid-bar">
        <span className="md-mermaid-label">mermaid</span>
        {!complete && <span className="md-mermaid-hint">生成中…</span>}
        {complete && !state && <span className="md-mermaid-hint">渲染中…</span>}
        {failed && <span className="md-mermaid-hint err" title={state.error}>无法渲染，显示源码</span>}
        <span className="grow" />
        {ready && (
          <div className="md-mermaid-seg">
            <button className={!showSource ? "on" : ""} onClick={() => setShowSource(false)}>预览</button>
            <button className={showSource ? "on" : ""} onClick={() => setShowSource(true)}>源码</button>
          </div>
        )}
        {ready && <button className="icon-btn" title="放大查看" onClick={() => setZoom(true)}><Icon name="maximize" /></button>}
        <button className="icon-btn" title="复制源码" onClick={copy}><Icon name="copy" /></button>
      </div>
      {source ? (
        <pre className="md-code md-mermaid-src"><code>{code}</code></pre>
      ) : (
        <div className="md-mermaid-svg" onDoubleClick={() => setZoom(true)} dangerouslySetInnerHTML={{ __html: state.svg }} />
      )}
      {zoom && ready && (
        <Modal title="Mermaid 图" width="90vw" onClose={() => setZoom(false)}>
          <div className="md-mermaid-svg md-mermaid-zoom" dangerouslySetInnerHTML={{ __html: state.svg }} />
        </Modal>
      )}
    </div>
  );
}
