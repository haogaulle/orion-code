import { useEffect, useRef } from "react";
import { Icon } from "../components/Icon";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { runMenuItems, type RunTarget } from "../components/RunConfigs";
import {
  attachPane,
  clearPane,
  copyFrom,
  focusSoon,
  hasSelection,
  pasteInto,
  SHORTCUTS,
  tabLabel,
  tabPanes,
  tabRun,
  terminalKey,
  useTerms,
  type TermNode,
  type TermTab,
} from "../lib/terminal";

/** A folder a new terminal can start in. */
export interface TermPlace {
  path: string;
  label: string;
}

function Pane({ scope, tab, id, multi }: { scope: string; tab: TermTab; id: string; multi: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const meta = useTerms((s) => s.meta[id]);
  useEffect(() => attachPane(id, ref.current!), [id]);
  const st = useTerms.getState();
  const menu = (e: React.MouseEvent) => {
    st.setFocus(id);
    const items: MenuItem[] = [
      { label: "复制", disabled: !hasSelection(id), onClick: () => copyFrom(id) },
      { label: "粘贴", onClick: () => pasteInto(id) },
      { label: "清屏", onClick: () => clearPane(id) },
      { separator: true },
      { label: "向右拆分", onClick: () => st.split(scope, "row") },
      { label: "向下拆分", onClick: () => st.split(scope, "col") },
      { label: tab.zoom ? "还原窗格" : "最大化窗格", disabled: !tab.zoom && !multi, onClick: () => st.toggleZoom(scope) },
      { separator: true },
      { label: "关闭窗格", danger: true, onClick: () => st.closePane(id) },
    ];
    openMenu(e, items);
  };
  return (
    <div
      className={`term-pane${multi && tab.focus === id ? " focused" : ""}`}
      data-pane-id={id}
      title={multi ? meta?.cwd : undefined}
      onMouseDown={() => st.setFocus(id)}
      onContextMenu={menu}
    >
      <div className="term-mount" ref={ref} />
    </div>
  );
}

function Divider({ scope, tab, node }: { scope: string; tab: TermTab; node: Extract<TermNode, { kind: "split" }> }) {
  const drag = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const box = e.currentTarget.parentElement!.getBoundingClientRect();
    const move = (ev: PointerEvent) => {
      const r = node.dir === "row" ? (ev.clientX - box.left) / box.width : (ev.clientY - box.top) / box.height;
      useTerms.getState().setRatio(scope, tab.id, node.id, r);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      document.body.classList.remove("resizing-row", "resizing-col");
      focusSoon(tab.focus);
    };
    document.body.classList.add(`resizing-${node.dir}`);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  return <div className={`term-divider is-${node.dir}`} onPointerDown={drag} onDoubleClick={() => useTerms.getState().setRatio(scope, tab.id, node.id, 0.5)} />;
}

function NodeView({ scope, tab, node, multi }: { scope: string; tab: TermTab; node: TermNode; multi: boolean }) {
  if (node.kind === "pane") return <Pane scope={scope} tab={tab} id={node.id} multi={multi} />;
  return (
    <div className={`term-split is-${node.dir}`}>
      <div className="term-cell" style={{ flex: `${node.ratio} 1 0` }}>
        <NodeView scope={scope} tab={tab} node={node.a} multi={multi} />
      </div>
      <Divider scope={scope} tab={tab} node={node} />
      <div className="term-cell" style={{ flex: `${1 - node.ratio} 1 0` }}>
        <NodeView scope={scope} tab={tab} node={node.b} multi={multi} />
      </div>
    </div>
  );
}

/**
 * Terminal tabs for one repository / workspace. `places[0]` is the default
 * folder; with several places, the + menu lets the user pick one.
 */
export function TerminalPanel({ scope, places, runs = [] }: { scope: string; places: TermPlace[]; runs?: RunTarget[] }) {
  const s = useTerms((st) => st.scopes[scope]);
  const meta = useTerms((st) => st.meta);
  const st = useTerms.getState();
  const tab = s?.tabs.find((t) => t.id === s.active);
  const home = places[0];

  // Open a first terminal when the panel is shown with none.
  useEffect(() => {
    if (home && !useTerms.getState().scopes[scope]?.tabs.length) useTerms.getState().newTab(scope, home.path, home.label);
  }, [scope, home?.path]); // eslint-disable-line react-hooks/exhaustive-deps

  // Give the terminal focus whenever the panel is shown.
  useEffect(() => {
    if (tab) focusSoon(tab.focus);
  }, [tab?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const newTab = (e: React.MouseEvent) => {
    if (places.length <= 1) {
      if (home) st.newTab(scope, home.path, home.label);
      return;
    }
    openMenu(e, places.map((p) => ({ label: `在「${p.label}」中打开`, onClick: () => st.newTab(scope, p.path, p.label) })));
  };

  // Shortcuts also work while focus is on the toolbar rather than inside a terminal.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if ((e.target as HTMLElement).closest(".xterm")) return;
    if (terminalKey(e.nativeEvent, scope) === "handled") e.preventDefault();
  };

  const runItems = runMenuItems(scope, runs);
  const multi = !!tab && !tab.zoom && tab.root.kind === "split";
  const help = SHORTCUTS.map(([k, v]) => `${k}　${v}`).join("\n");

  return (
    <div className="term-panel" onKeyDown={onKeyDown}>
      <div className="term-bar">
        <div className="term-tabs">
          {s?.tabs.map((t) => {
            const n = tabPanes(t).length;
            const r = tabRun(t, meta);
            const live = r && r.meta.runState !== "done";
            const stopping = r?.meta.runState === "stopping";
            return (
              <div
                key={t.id}
                className={`term-tab${t.id === s.active ? " on" : ""}`}
                title={r ? `${r.meta.cwd}\n${r.meta.run}${live ? "" : "\n（已结束）"}` : meta[t.focus]?.cwd}
                onClick={() => st.setActive(scope, t.id)}
                onAuxClick={(e) => e.button === 1 && st.closeTab(scope, t.id)}
                onContextMenu={(e) =>
                  openMenu(e, [
                    ...(r
                      ? [
                          ...(live ? [{ label: stopping ? "正在停止…" : "停止", disabled: stopping, onClick: () => st.stopRun(r.id) }] : []),
                          { label: "重新运行", disabled: stopping, onClick: () => st.rerun(r.id) },
                          { separator: true },
                        ]
                      : []),
                    { label: "关闭标签", danger: true, onClick: () => st.closeTab(scope, t.id) },
                  ])
                }
              >
                <Icon name={r ? "play" : "terminal"} size={12} className={live ? "term-run-icon" : undefined} />
                <span className="ellipsis">{tabLabel(t, meta)}</span>
                {n > 1 && <span className="count">{n}</span>}
                {live && (
                  <button className="term-tab-x term-tab-stop" title={stopping ? "正在停止…" : "停止运行"} disabled={stopping} onClick={(e) => (e.stopPropagation(), st.stopRun(r.id))}>
                    <Icon name="stop" size={10} />
                  </button>
                )}
                <button className="term-tab-x" title="关闭标签" onClick={(e) => (e.stopPropagation(), st.closeTab(scope, t.id))}>
                  <Icon name="x" size={11} />
                </button>
              </div>
            );
          })}
          <button className="icon-btn" title={places.length > 1 ? "新建终端（选择目录）" : "新建终端"} onClick={newTab}>
            <Icon name="plus" size={14} />
          </button>
        </div>
        <div className="term-tools">
          {runItems.length > 0 && (
            <button
              className="icon-btn term-run-icon"
              title="运行 / 停止项目命令"
              onClick={(e) => {
                const r = e.currentTarget.getBoundingClientRect();
                openMenu({ clientX: r.left, clientY: r.bottom + 4 }, runItems);
              }}
            >
              <Icon name="play" size={14} />
            </button>
          )}
          <button className="icon-btn" disabled={!tab} title="向右拆分" onClick={() => st.split(scope, "row")}>
            <Icon name="splitRight" size={15} />
          </button>
          <button className="icon-btn" disabled={!tab} title="向下拆分" onClick={() => st.split(scope, "col")}>
            <Icon name="splitDown" size={15} />
          </button>
          <button className={`icon-btn${tab?.zoom ? " on" : ""}`} disabled={!tab || (!tab.zoom && tab.root.kind === "pane")} title="最大化 / 还原当前窗格" onClick={() => st.toggleZoom(scope)}>
            <Icon name="maximize" size={14} />
          </button>
          <button className="icon-btn" disabled={!tab} title="关闭当前窗格" onClick={() => tab && st.closePane(tab.focus)}>
            <Icon name="trash" size={14} />
          </button>
          <span className="term-help" title={help}>
            <Icon name="keyboard" size={15} />
          </span>
        </div>
      </div>
      <div className="term-body">
        {tab ? (
          <div className="term-tab-body" data-term-tab={tab.id} key={tab.id}>
            {tab.zoom ? (
              <Pane scope={scope} tab={tab} id={tab.zoom} multi={false} />
            ) : (
              <NodeView scope={scope} tab={tab} node={tab.root} multi={multi} />
            )}
          </div>
        ) : (
          <div className="empty col">
            <div>没有打开的终端</div>
            {home && (
              <button className="btn sm" onClick={() => st.newTab(scope, home.path, home.label)}>
                <Icon name="terminal" size={14} /> 新建终端
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
