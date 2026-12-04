import { isMac } from "./terminal";

/** Shows / hides the right side panel of the AI session view (⌘⌥B on macOS), next to Ctrl+B for the left sidebar. */
export const SIDE_TOGGLE_HINT = isMac ? "⌘⌥B" : "Ctrl+Alt+B";

export function isSideToggleKey(e: KeyboardEvent): boolean {
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  return mod && e.altKey && !e.shiftKey && e.code === "KeyB" && !e.repeat;
}
