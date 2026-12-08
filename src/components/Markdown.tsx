import { MouseEvent, ReactNode, createContext, memo, useContext, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { classifyHref, type LinkTarget } from "../lib/links";
import { useStore } from "../lib/store";
import { errMsg } from "../lib/util";
import { Icon } from "./Icon";
import { MermaidBlock } from "./MermaidBlock";

/** Opens code-location links; supplied by the view that knows the session's folder. */
export const FileLinkContext = createContext<((t: Extract<LinkTarget, { kind: "file" }>) => void) | null>(null);

/** Link label: inline code, one level of balanced `[...]`, or plain text. */
const LABEL = String.raw`(?:\`[^\`\n]+\`|\[[^\[\]\n]*\]|[^\[\]\n])+`;
/** Link target: `<...>` or text with at most one level of balanced parentheses. */
const HREF = String.raw`(?:<[^>\n]+>|(?:[^()\n]|\([^()\n]*\))+)`;
const LINK = new RegExp(String.raw`^\[(${LABEL})\]\((${HREF})\)$`);
const INLINE_SRC = String.raw`(\`[^\`\n]+\`)|(\*\*(?!\s)(?:\`[^\`\n]+\`|[^\`\n])+?(?<!\s)\*\*(?!\*))|(\[${LABEL}\]\(${HREF}\))|((?<!\*)\*(?![*\s])(?:\`[^\`\n]+\`|[^*\`\n])+(?<!\s)\*(?!\*))`;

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

/** Fenced code block with a copy button in its top-right corner. */
function CodeBlock({ code }: { code: string }) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = () =>
    navigator.clipboard.writeText(code).then(
      () => {
        setCopied(true);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(() => setCopied(false), 1500);
      },
      (e) => useStore.getState().toast(`复制失败：${errMsg(e)}`, "error"),
    );
  return (
    <div className="md-code-wrap">
      <pre className="md-code"><code>{code}</code></pre>
      <button className={`icon-btn md-code-copy${copied ? " done" : ""}`} title={copied ? "已复制" : "复制代码"} onClick={copy}>
        <Icon name={copied ? "check" : "copy"} size={13} />
      </button>
    </div>
  );
}

/** Small, dependency-free markdown renderer for agent replies. */
function inline(text: string, key: string, inLink = false): ReactNode[] {
  const out: ReactNode[] = [];
  const re = new RegExp(INLINE_SRC, "g");
  let last = 0;
  let m: RegExpExecArray | null;
  let i = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index));
    const t = m[0];
    const k = `${key}-${i++}`;
    if (t.startsWith("`")) out.push(<code key={k}>{t.slice(1, -1)}</code>);
    else if (t.startsWith("**")) out.push(<b key={k}>{inline(t.slice(2, -2), k, inLink)}</b>);
    else if (t.startsWith("[")) {
      const mm = LINK.exec(t);
      if (mm && !inLink) out.push(<Link key={k} href={mm[2]}>{inline(mm[1], k, true)}</Link>);
      else out.push(t);
    } else out.push(<i key={k}>{inline(t.slice(1, -1), k, inLink)}</i>);
    last = m.index + t.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** ATX heading: up to 3 spaces of indent, 1–6 `#`, optional closing `#`s. */
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/;
/** Thematic break: 3+ matching `-`, `*` or `_` with optional spaces. */
const HR = /^ {0,3}(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,})$/;

/**
 * `doc`: render a markdown file (headings keep their real level). Without it,
 * headings in agent replies are shifted down two levels to stay small in the chat.
 */
export const Markdown = memo(function Markdown({ text, doc = false }: { text: string; doc?: boolean }) {
  // Files from Windows end lines with CRLF and may start with a BOM.
  const lines = text.replace(/^\uFEFF/, "").split(/\r\n|\r|\n/);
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
      // Unclosed while a reply is still streaming in.
      const closed = i < lines.length;
      i++;
      if (fence[1].toLowerCase() === "mermaid") blocks.push(<MermaidBlock key={k++} code={buf.join("\n")} complete={closed} />);
      else blocks.push(<CodeBlock key={k++} code={buf.join("\n")} />);
      continue;
    }
    const h = HEADING.exec(line);
    if (h) {
      const L = Math.min(h[1].length + (doc ? 0 : 2), 6);
      const Tag = `h${L}` as "h3";
      blocks.push(<Tag key={k++}>{inline(h[2] ?? "", `h${k}`)}</Tag>);
      i++;
      continue;
    }
    if (HR.test(line)) {
      blocks.push(<hr key={k++} />);
      i++;
      continue;
    }
    if (/^\s*([-*+]|\d+\.)\s+/.test(line)) {
      const ordered = /^\s*\d+\./.test(line);
      const items: ReactNode[] = [];
      while (i < lines.length && /^\s*([-*+]|\d+\.)\s+/.test(lines[i]) && !HR.test(lines[i])) {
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
    while (i < lines.length && lines[i].trim() && !HEADING.test(lines[i]) && !HR.test(lines[i]) && !/^\s*(```|([-*+]|\d+\.)\s|>|\|)/.test(lines[i])) buf.push(lines[i++]);
    if (!buf.length) buf.push(lines[i++]);
    blocks.push(<p key={k++}>{buf.flatMap((b, bi) => (bi ? [<br key={`br${bi}`} />, ...inline(b, `p${k}-${bi}`)] : inline(b, `p${k}-${bi}`)))}</p>);
  }
  return <div className={doc ? "md md-doc" : "md"}>{blocks}</div>;
});
