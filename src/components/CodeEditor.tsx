import { useEffect, useRef } from "react";
import { basicSetup } from "codemirror";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { indentWithTab } from "@codemirror/commands";
import { HighlightStyle, LanguageDescription, indentUnit, syntaxHighlighting } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { tags as t } from "@lezer/highlight";
import type { Buffer } from "../lib/files";

const langComp = new Compartment();
const wrapComp = new Compartment();

/** Language support for a file name (loaded on demand), or null. */
export function languageFor(name: string): LanguageDescription | null {
  return LanguageDescription.matchFilename(languages, name);
}

const theme = EditorView.theme({
  "&": { height: "100%", backgroundColor: "var(--bg)", color: "var(--fg)", fontSize: "13px" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55" },
  ".cm-content": { caretColor: "var(--accent)", padding: "6px 0 40vh" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--accent)", borderLeftWidth: "2px" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "var(--editor-selection)",
  },
  ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--fg3)", border: "none", paddingRight: "4px" },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 6px 0 14px" },
  ".cm-activeLine": { backgroundColor: "var(--editor-active-line)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--fg)" },
  ".cm-foldPlaceholder": { backgroundColor: "var(--bg3)", border: "1px solid var(--line2)", color: "var(--fg2)", padding: "0 4px" },
  ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": { backgroundColor: "var(--accent-bg)", outline: "1px solid var(--line2)" },
  ".cm-selectionMatch": { backgroundColor: "var(--editor-match)" },
  ".cm-searchMatch": { backgroundColor: "var(--yellow-bg)", outline: "1px solid var(--yellow)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "var(--accent-bg)", outline: "1px solid var(--accent)" },
  ".cm-panels": { backgroundColor: "var(--bg2)", color: "var(--fg)" },
  ".cm-panels.cm-panels-bottom": { borderTop: "1px solid var(--line)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-panel.cm-search": { padding: "6px 10px", fontSize: "12px" },
  ".cm-panel.cm-search input, .cm-panel.cm-gotoLine input": {
    background: "var(--bg)", border: "1px solid var(--line2)", borderRadius: "5px", padding: "2px 6px", color: "var(--fg)", outline: "none",
  },
  ".cm-panel.cm-search input:focus": { borderColor: "var(--accent)" },
  ".cm-panel.cm-search button, .cm-panel.cm-gotoLine button": {
    background: "var(--bg3)", backgroundImage: "none", border: "1px solid var(--line2)", borderRadius: "5px", color: "var(--fg)", padding: "1px 8px",
  },
  ".cm-panel.cm-search label": { color: "var(--fg2)" },
  ".cm-panel button[name=close]": { color: "var(--fg2)", fontSize: "16px" },
  ".cm-tooltip": { backgroundColor: "var(--bg2)", border: "1px solid var(--line2)", borderRadius: "6px", color: "var(--fg)" },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": { backgroundColor: "var(--accent-bg)", color: "var(--fg)" },
  ".cm-trailingSpace": { backgroundColor: "var(--red-bg)" },
});

const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.controlKeyword, t.operatorKeyword, t.moduleKeyword, t.definitionKeyword, t.modifier], color: "var(--syn-keyword)" },
  { tag: [t.string, t.special(t.string), t.character, t.docString], color: "var(--syn-string)" },
  { tag: [t.number, t.bool, t.null, t.atom, t.unit], color: "var(--syn-number)" },
  { tag: [t.comment, t.lineComment, t.blockComment, t.docComment], color: "var(--syn-comment)", fontStyle: "italic" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], color: "var(--syn-function)" },
  { tag: [t.typeName, t.className, t.namespace, t.standard(t.typeName)], color: "var(--syn-type)" },
  { tag: [t.propertyName, t.attributeName], color: "var(--syn-property)" },
  { tag: [t.tagName, t.angleBracket], color: "var(--syn-tag)" },
  { tag: [t.regexp, t.escape, t.special(t.variableName), t.url], color: "var(--syn-regexp)" },
  { tag: [t.self, t.constant(t.variableName), t.standard(t.variableName)], color: "var(--syn-number)" },
  { tag: [t.meta, t.annotation, t.processingInstruction, t.labelName], color: "var(--syn-meta)" },
  { tag: [t.operator, t.punctuation, t.separator, t.bracket], color: "var(--fg2)" },
  { tag: t.heading, color: "var(--syn-function)", fontWeight: "700" },
  { tag: t.strong, fontWeight: "700" },
  { tag: t.emphasis, fontStyle: "italic" },
  { tag: t.strikethrough, textDecoration: "line-through" },
  { tag: t.link, color: "var(--syn-regexp)", textDecoration: "underline" },
  { tag: [t.inserted], color: "var(--green)" },
  { tag: [t.deleted], color: "var(--red)" },
  { tag: t.changed, color: "var(--yellow)" },
  { tag: t.invalid, color: "var(--red)" },
]);

/** Indent with tabs or the most common leading-space width found in the first lines. */
function detectIndent(state: EditorState): string {
  let tabs = 0;
  const widths: Record<number, number> = {};
  let prev = 0;
  for (let i = 1; i <= Math.min(state.doc.lines, 400); i++) {
    const text = state.doc.line(i).text;
    if (!text.trim()) continue;
    if (text[0] === "\t") {
      tabs++;
      continue;
    }
    const n = text.length - text.trimStart().length;
    const d = Math.abs(n - prev);
    if (d >= 2 && d <= 8) widths[d] = (widths[d] ?? 0) + 1;
    prev = n;
  }
  const best = Object.entries(widths).sort((a, b) => b[1] - a[1])[0];
  if (tabs > (best?.[1] ?? 0)) return "\t";
  return " ".repeat(best ? Number(best[0]) : 2);
}

function extensions(buf: Buffer, wrap: boolean, readOnly: boolean): Extension[] {
  return [
    basicSetup,
    readOnly ? EditorState.readOnly.of(true) : [],
    keymap.of([indentWithTab]),
    theme,
    syntaxHighlighting(highlight),
    langComp.of([]),
    wrapComp.of(wrap ? EditorView.lineWrapping : []),
    EditorView.updateListener.of((u) => {
      buf.state = u.state;
      if (u.docChanged) buf.onDirty?.(!u.state.doc.eq(buf.saved));
      if (u.docChanged || u.selectionSet) {
        const sel = u.state.selection.main;
        const line = u.state.doc.lineAt(sel.head);
        buf.onCursor?.(line.number, sel.head - line.from + 1, Math.abs(sel.to - sel.from));
      }
    }),
  ];
}

export function CodeEditor({ buf, name, wrap, autoFocus, reveal, readOnly = false, onDirty, onCursor }: {
  buf: Buffer;
  /** File name, used to pick the language. */
  name: string;
  wrap: boolean;
  autoFocus?: boolean;
  /** Changes when `buf.reveal` holds a new location to jump to. */
  reveal?: number;
  /** Selectable and searchable, but not editable (previews). */
  readOnly?: boolean;
  onDirty: (dirty: boolean) => void;
  onCursor: (line: number, col: number, selected: number) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  buf.onDirty = onDirty;
  buf.onCursor = onCursor;

  useEffect(() => {
    let state = buf.state;
    if (!state) {
      state = EditorState.create({ doc: buf.saved, extensions: extensions(buf, wrap, readOnly), selection: { anchor: Math.min(buf.cursor ?? 0, buf.saved.length) } });
      const unit = detectIndent(state);
      state = state.update({ effects: langComp.reconfigure(indentUnit.of(unit)) }).state;
    }
    buf.state = state;
    const v = new EditorView({ state, parent: host.current! });
    view.current = v;
    const onScroll = () => (buf.scroll = v.scrollDOM.scrollTop);
    v.scrollDOM.addEventListener("scroll", onScroll, { passive: true });
    if (buf.scroll) requestAnimationFrame(() => (v.scrollDOM.scrollTop = buf.scroll ?? 0));
    else if (buf.cursor) v.dispatch({ effects: EditorView.scrollIntoView(v.state.selection.main.head, { y: "center" }) });
    const sel = v.state.selection.main;
    const line = v.state.doc.lineAt(sel.head);
    onCursor(line.number, sel.head - line.from + 1, sel.to - sel.from);
    if (autoFocus) v.focus();

    // Load the language grammar once per buffer; it then lives in the saved state.
    let live = true;
    const desc = languageFor(name);
    const unit = v.state.facet(indentUnit);
    if (desc && !buf.lang) {
      desc.load().then((support) => {
        if (!live) return;
        buf.lang = desc.name;
        v.dispatch({ effects: langComp.reconfigure([support, indentUnit.of(unit)]) });
      }).catch(() => {});
    }
    return () => {
      live = false;
      v.scrollDOM.removeEventListener("scroll", onScroll);
      buf.state = v.state;
      v.destroy();
      view.current = null;
    };
    // The buffer object is replaced when the file is reloaded; `name` changes on rename.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [buf]);

  // Jump to a location asked for by a link (runs after the mount effect above).
  useEffect(() => {
    const v = view.current;
    const target = buf.reveal;
    if (!v || !target) return;
    buf.reveal = undefined;
    // Next frame: after the mount effect's scroll restore and once the view is laid out.
    const id = requestAnimationFrame(() => {
      const doc = v.state.doc;
      const from = doc.line(Math.min(Math.max(target.line, 1), doc.lines));
      const to = target.endLine ? doc.line(Math.min(Math.max(target.endLine, from.number), doc.lines)) : from;
      const anchor = target.col && !target.endLine ? Math.min(from.from + target.col - 1, from.to) : from.from;
      const head = target.endLine ? to.to : anchor;
      v.dispatch({ selection: { anchor, head }, effects: EditorView.scrollIntoView(anchor, { y: "center" }) });
      v.focus();
    });
    return () => cancelAnimationFrame(id);
  }, [buf, reveal]);

  useEffect(() => {
    view.current?.dispatch({ effects: wrapComp.reconfigure(wrap ? EditorView.lineWrapping : []) });
  }, [wrap]);

  return <div className="code-editor" ref={host} />;
}
