import { useEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "./Icon";

export interface PickerOption {
  value: string;
  label: string;
  desc?: string;
}

/** A compact dropdown that opens upward, for the chat composer toolbar. */
export function Picker({
  icon,
  label,
  title,
  heading,
  options,
  value,
  disabled,
  onSelect,
  footer,
  note,
  searchable,
}: {
  icon?: string;
  label: ReactNode;
  title?: string;
  heading?: string;
  options: PickerOption[];
  value: string;
  disabled?: boolean;
  onSelect: (value: string) => void;
  footer?: { label: string; onClick: () => void } | { label: string; onClick: () => void }[];
  /** A muted line under the heading (where the list came from, a warning...). */
  note?: ReactNode;
  /** Show a filter box once the list is longer than this. */
  searchable?: number;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const footers = footer ? (Array.isArray(footer) ? footer : [footer]) : [];
  const showSearch = searchable !== undefined && options.length > searchable;
  const q = query.trim().toLowerCase();
  const shown = q ? options.filter((o) => o.value.toLowerCase().includes(q) || o.label.toLowerCase().includes(q)) : options;
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    const blur = () => setOpen(false);
    window.addEventListener("mousedown", down);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("mousedown", down);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", blur);
    };
  }, [open]);

  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  useEffect(() => {
    if (!open) setQuery("");
  }, [open]);

  return (
    <div className="picker" ref={ref}>
      <button type="button" className={`picker-btn ${open ? "open" : ""}`} disabled={disabled} title={title} onClick={() => setOpen((o) => !o)}>
        {icon && <Icon name={icon} size={12} />}
        <span className="ellipsis">{label}</span>
        <Icon name="chevron" size={11} className="caret" />
      </button>
      {open && (
        <div className="picker-menu" role="listbox">
          {heading && <div className="picker-head">{heading}</div>}
          {note && <div className="picker-note">{note}</div>}
          {showSearch && (
            <input
              className="input sm picker-search"
              autoFocus
              placeholder="搜索…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && shown.length > 0) {
                  setOpen(false);
                  if (shown[0].value !== value) onSelect(shown[0].value);
                }
              }}
            />
          )}
          <div className="picker-list">
          {shown.map((o) => (
            <button
              key={o.value}
              type="button"
              role="option"
              aria-selected={o.value === value}
              className="picker-item"
              onClick={() => {
                setOpen(false);
                if (o.value !== value) onSelect(o.value);
              }}
            >
              <span className="check">{o.value === value && <Icon name="check" size={13} />}</span>
              <span className="picker-text">
                <span className="ellipsis">{o.label}</span>
                {o.desc && <span className="picker-desc">{o.desc}</span>}
              </span>
            </button>
          ))}
          {shown.length === 0 && <div className="picker-note">没有匹配的项</div>}
          </div>
          {footers.length > 0 && <div className="ctx-sep" />}
          {footers.map((f) => (
            <button
              key={f.label}
              type="button"
              className="picker-item"
              onClick={() => {
                setOpen(false);
                f.onClick();
              }}
            >
              <span className="check" />
              <span className="picker-text">{f.label}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
