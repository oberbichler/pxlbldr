// Keyboard-target checks shared by the grid and the detail view.

const NON_TEXT_INPUTS = ["checkbox", "radio", "range", "button", "submit"];

/** Text entry fields keep Cmd+A / Esc for themselves. */
export function isTextEntry(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  if (t instanceof HTMLInputElement) return !NON_TEXT_INPUTS.includes(t.type);
  return t.isContentEditable || t.tagName === "TEXTAREA";
}

/** Controls that react to Space themselves (incl. a focused video: Space = play/pause). */
export function isControl(t: EventTarget | null): boolean {
  return t instanceof HTMLElement && ["INPUT", "SELECT", "TEXTAREA", "BUTTON", "VIDEO"].includes(t.tagName);
}
