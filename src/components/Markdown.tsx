import { MouseEvent, ReactNode, createContext, memo, useContext } from "react";
import { api } from "../lib/api";
import { classifyHref, type LinkTarget } from "../lib/links";
import { useStore } from "../lib/store";
import { errMsg } from "../lib/util";

/** Opens code-location links; supplied by the view that knows the session's folder. */
export const FileLinkContext = createContext<((t: Extract<LinkTarget, { kind: "file" }>) => void) | null>(null);

/** Link target: `<...>` or text with at most one level of balanced parentheses. */
const HREF = String.raw`(?:<[^>\n]+>|(?:[^()\n]|\([^()\n]*\))+)`;
const LINK = new RegExp(String.raw`^\[([^\]]+)\]\((${HREF})\)$`);

function Link({ href, children }: { href: string; children: ReactNode }) {
  const onFile = useContext(FileLinkContext);
  const target = classifyHref(href);
  const onClick = (e: MouseEvent) => {
    // Never let the webview navigate or try to open a window.
    e.preventDefault();
    if (target.kind === "web") api.openUrl(target.url).catch((err) => useStore.getState().toast(`打开链接失败：${errMsg(err)}`, "error"));
    else if (target.kind === "file") {
      if (onFile) onFile(target);
      else useStore.getState().toast("无法在此处打开文件链接", "error");
    }
  };
  const title = target.kind === "file" ? target.path + (target.line ? `:${target.line}${target.endLine ? `-${target.endLine}` : ""}` : "") : href;
  return <a href={href} title={title} onClick={onClick} className={target.kind === "none" ? "md-link-dead" : undefined}>{children}</a>;
}

/** Small, dependency-free markdown renderer for agent replies. */
function inline(text: string, key: string): ReactNode[] {
  const out: ReactNode[] = [];
  const re = new RegExp(String.raw`(\`[^\`]+\`)|(\*\*[^*]+\*\*)|(\[[^\]]+\]\(${HREF}\))|(\*[^*\s][^*]*\*)`, "g");
  let last = 0;
  let m: RegExpExecArray | null;
  let i = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index));
    const t = m[0];
    const k = `${key}-${i++}`;
    if (t.startsWith("`")) out.push(<code key={k}>{t.slice(1, -1)}</code>);
    else if (t.startsWith("**")) out.push(<b key={k}>{t.slice(2, -2)}</b>);
    else if (t.startsWith("[")) {
      const mm = LINK.exec(t)!;
      out.push(<Link key={k} href={mm[2]}>{inline(mm[1], k)}</Link>);
    } else out.push(<i key={k}>{t.slice(1, -1)}</i>);
    last = m.index + t.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  const lines = text.split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let k = 0;
  while (i < lines.length) {
    const line = lines[i];
    const fence = /^\s*```(\w*)/.exec(line);
    if (fence) {
      const buf: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```/.test(lines[i])) buf.push(lines[i++]);
      i++;
      blocks.push(<pre key={k++} className="md-code"><code>{buf.join("\n")}</code></pre>);
      continue;
    }
    const h = /^(#{1,4})\s+(.*)$/.exec(line);
    if (h) {
      const L = Math.min(h[1].length + 2, 6);
      const Tag = `h${L}` as "h3";
      blocks.push(<Tag key={k++}>{inline(h[2], `h${k}`)}</Tag>);
      i++;
      continue;
    }
    if (/^\s*([-*+]|\d+\.)\s+/.test(line)) {
      const ordered = /^\s*\d+\./.test(line);
      const items: ReactNode[] = [];
      while (i < lines.length && /^\s*([-*+]|\d+\.)\s+/.test(lines[i])) {
        const content = lines[i].replace(/^\s*([-*+]|\d+\.)\s+/, "");
        items.push(<li key={i}>{inline(content, `l${i}`)}</li>);
        i++;
      }
      blocks.push(ordered ? <ol key={k++}>{items}</ol> : <ul key={k++}>{items}</ul>);
      continue;
    }
    if (/^\s*>/.test(line)) {
      const buf: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) buf.push(lines[i++].replace(/^\s*>\s?/, ""));
      blocks.push(<blockquote key={k++}>{inline(buf.join(" "), `q${k}`)}</blockquote>);
      continue;
    }
    if (/^\s*\|.*\|\s*$/.test(line)) {
      const rows: string[][] = [];
      while (i < lines.length && /^\s*\|.*\|\s*$/.test(lines[i])) {
        const cells = lines[i].trim().slice(1, -1).split("|").map((c) => c.trim());
        if (!cells.every((c) => /^:?-+:?$/.test(c))) rows.push(cells);
        i++;
      }
      blocks.push(
        <table key={k++} className="md-table">
          <tbody>
            {rows.map((r, ri) => (
              <tr key={ri}>{r.map((c, ci) => (ri === 0 ? <th key={ci}>{inline(c, `t${ri}${ci}`)}</th> : <td key={ci}>{inline(c, `t${ri}${ci}`)}</td>))}</tr>
            ))}
          </tbody>
        </table>,
      );
      continue;
    }
    if (!line.trim()) {
      i++;
      continue;
    }
    const buf: string[] = [];
    while (i < lines.length && lines[i].trim() && !/^\s*(```|#{1,4}\s|([-*+]|\d+\.)\s|>|\|)/.test(lines[i])) buf.push(lines[i++]);
    if (!buf.length) buf.push(lines[i++]);
    blocks.push(<p key={k++}>{buf.flatMap((b, bi) => (bi ? [<br key={`br${bi}`} />, ...inline(b, `p${k}-${bi}`)] : inline(b, `p${k}-${bi}`)))}</p>);
  }
  return <div className="md">{blocks}</div>;
});
