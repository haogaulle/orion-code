import { useEffect, useState } from "react";
import { api } from "../lib/api";
import type { Attachment } from "../lib/types";
import { Icon } from "./Icon";

const previews = new Map<string, Promise<string | null>>();

/** A `data:` URL thumbnail of an image attachment (cached per path). */
export function useAttachmentPreview(att: Attachment | undefined, given?: string) {
  const [src, setSrc] = useState<string | null>(given ?? null);
  useEffect(() => {
    if (given) {
      setSrc(given);
      return;
    }
    if (!att || !att.mime.startsWith("image/")) {
      setSrc(null);
      return;
    }
    let live = true;
    let p = previews.get(att.path);
    if (!p) {
      p = api.attachmentPreview(att.path).catch(() => null);
      previews.set(att.path, p);
    }
    p.then((s) => live && setSrc(s));
    return () => {
      live = false;
    };
  }, [att?.path, att?.mime, given]);
  return src;
}

export function fmtSize(n: number): string {
  if (!n) return "";
  if (n >= 1048576) return `${(n / 1048576).toFixed(1)} MB`;
  if (n >= 1024) return `${Math.round(n / 1024)} KB`;
  return `${n} B`;
}

export function AttachmentChip({
  att,
  name,
  mime,
  size,
  preview,
  pending,
  onRemove,
}: {
  att?: Attachment;
  name: string;
  mime: string;
  size?: number;
  /** Local preview while the file is being saved. */
  preview?: string;
  pending?: boolean;
  onRemove?: () => void;
}) {
  const src = useAttachmentPreview(att, preview);
  const image = mime.startsWith("image/");
  return (
    <div className={`att-chip ${image && src ? "image" : ""} ${pending ? "pending" : ""}`} title={att?.path ?? name}>
      {image && src ? <img src={src} alt={name} draggable={false} /> : <span className="att-icon"><Icon name="file" size={16} /></span>}
      {!(image && src) && (
        <span className="att-meta">
          <span className="att-name ellipsis">{name}</span>
          {size ? <span className="att-size">{fmtSize(size)}</span> : null}
        </span>
      )}
      {pending && <span className="att-busy"><span className="spinner" /></span>}
      {onRemove && (
        <button type="button" className="att-remove" title="移除" onClick={onRemove}>
          <Icon name="x" size={11} />
        </button>
      )}
    </div>
  );
}
