import { useMemo } from "react";

interface Line {
  t: "add" | "del" | "ctx" | "hunk" | "meta";
  text: string;
  a?: number;
  b?: number;
}

function parse(diff: string): Line[] {
  const out: Line[] = [];
  let a = 0;
  let b = 0;
  let inHunk = false;
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("@@")) {
      const m = /@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(raw);
      a = m ? parseInt(m[1]) : 0;
      b = m ? parseInt(m[2]) : 0;
      inHunk = true;
      out.push({ t: "hunk", text: raw });
    } else if (!inHunk || raw.startsWith("diff --git")) {
      inHunk = false;
      if (raw.startsWith("diff --git") || raw.startsWith("Binary") || raw.startsWith("new file") || raw.startsWith("deleted file") || raw.startsWith("rename")) {
        out.push({ t: "meta", text: raw });
      }
    } else if (raw.startsWith("+")) {
      out.push({ t: "add", text: raw.slice(1), b: b++ });
    } else if (raw.startsWith("-")) {
      out.push({ t: "del", text: raw.slice(1), a: a++ });
    } else if (raw.startsWith("\\")) {
      out.push({ t: "meta", text: raw });
    } else if (raw.length || inHunk) {
      out.push({ t: "ctx", text: raw.slice(1), a: a++, b: b++ });
    }
  }
  while (out.length && out[out.length - 1].t === "ctx" && out[out.length - 1].text === "") out.pop();
  return out;
}

export function DiffView({ diff }: { diff: string }) {
  const lines = useMemo(() => parse(diff), [diff]);
  if (!diff.trim()) return <div className="empty">没有差异</div>;
  return (
    <div className="diff">
      <table>
        <tbody>
          {lines.map((l, i) => (
            <tr key={i} className={`dl ${l.t}`}>
              <td className="ln">{l.a ?? ""}</td>
              <td className="ln">{l.b ?? ""}</td>
              <td className="code">
                <span className="sign">{l.t === "add" ? "+" : l.t === "del" ? "-" : " "}</span>
                {l.text}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** Mini diff for an Edit tool call (old_string → new_string). */
export function InlineEdit({ oldText, newText }: { oldText: string; newText: string }) {
  const ol = oldText.split("\n");
  const nl = newText.split("\n");
  return (
    <div className="diff small">
      <table>
        <tbody>
          {ol.map((t, i) => (
            <tr key={"o" + i} className="dl del"><td className="code"><span className="sign">-</span>{t}</td></tr>
          ))}
          {nl.map((t, i) => (
            <tr key={"n" + i} className="dl add"><td className="code"><span className="sign">+</span>{t}</td></tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
