/** Shared loading indicators. */

/** Centered spinner with a label, for a pane whose content is not there yet. */
export function Loading({ text = "加载中", className = "" }: { text?: string; className?: string }) {
  return (
    <div className={`loading ${className}`}>
      <span className="spinner" /> {text}…
    </div>
  );
}

/** Indeterminate bar along the top edge of its (position: relative) parent. */
export function ProgressBar({ active }: { active: boolean }) {
  return active ? <div className="progress-bar" role="progressbar" aria-busy="true" /> : null;
}

/** Placeholder list rows with a shimmer, shown while a list loads the first time. */
export function SkeletonRows({ rows = 8, graph = false }: { rows?: number; graph?: boolean }) {
  return (
    <div className="skeleton-list" aria-hidden>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="skeleton-row">
          {graph && <span className="sk sk-dot" />}
          <span className="sk" style={{ width: `${35 + ((i * 37) % 45)}%` }} />
          {graph && <span className="sk sk-fixed" />}
          {graph && <span className="sk sk-fixed" />}
        </div>
      ))}
    </div>
  );
}
