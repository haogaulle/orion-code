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
}: {
  icon?: string;
  label: ReactNode;
  title?: string;
  heading?: string;
  options: PickerOption[];
  value: string;
  disabled?: boolean;
  onSelect: (value: string) => void;
  footer?: { label: string; onClick: () => void };
}) {
  const [open, setOpen] = useState(false);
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
          {options.map((o) => (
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
          {footer && (
            <>
              <div className="ctx-sep" />
              <button
                type="button"
                className="picker-item"
                onClick={() => {
                  setOpen(false);
                  footer.onClick();
                }}
              >
                <span className="check" />
                <span className="picker-text">{footer.label}</span>
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}
