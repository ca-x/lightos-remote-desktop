import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import { ChevronLeft } from "lucide-react";
import { useTranslation } from "react-i18next";

const positionKey = "lightos-desktop-drawer-handle-position";
const clamp = (ratio: number) => Math.max(0, Math.min(1, ratio));

function initialPosition() {
  try {
    const stored = localStorage.getItem(positionKey);
    if (stored !== null && Number.isFinite(Number(stored))) return clamp(Number(stored));
  } catch { /* Private webviews may not have storage. */ }
  return 0.5;
}

export function DesktopDrawerHandle({ enabled, open, onOpen }: { enabled: boolean; open: boolean; onOpen: () => void }) {
  const { t } = useTranslation();
  const rail = useRef<HTMLElement>(null);
  const drag = useRef<{ id: number; start: number; offset: number; previous: number; moved: boolean; rotated: boolean;
    button: HTMLButtonElement; listeners: AbortController } | null>(null);
  const suppressClick = useRef(false);
  const [initial] = useState(initialPosition);
  const position = useRef(initial);
  useEffect(() => () => { drag.current?.listeners.abort(); drag.current = null; }, []);

  function move(button: HTMLButtonElement, ratio: number) {
    position.current = clamp(ratio);
    button.style.setProperty("--drawer-handle-position", String(position.current));
  }
  function save() {
    try { localStorage.setItem(positionKey, String(position.current)); } catch { /* The current position still applies. */ }
  }
  function travel(button: HTMLButtonElement) {
    return Math.max(0, (rail.current?.clientHeight ?? 0) - button.offsetHeight);
  }
  function startDrag(event: ReactPointerEvent<HTMLButtonElement>) {
    if (!event.isPrimary || event.button !== 0 || drag.current) return;
    const button = event.currentTarget;
    const listeners = new AbortController();
    const options = { capture: true, signal: listeners.signal };
    const rotated = !!button.closest(".mobile-landscape.picture-rotated");
    const bounds = button.getBoundingClientRect();
    const start = rotated ? -event.clientX : event.clientY;
    suppressClick.current = false;
    drag.current = { id: event.pointerId, start, offset: start - (rotated ? -bounds.right : bounds.top),
      previous: position.current, moved: false, rotated, button, listeners };
    // Some embedded browsers lose capture at the screen edge. Keep tracking
    // this gesture in the window and don't let its drag events reach the desktop.
    window.addEventListener("pointermove", dragTo, options);
    window.addEventListener("pointerup", finishDrag, options);
    window.addEventListener("pointercancel", finishDrag, options);
    // Focus moving from the remote canvas to the button also dispatches blur.
    // Only a non-capturing listener sees the window's own focus loss.
    window.addEventListener("blur", () => endDrag(false, true), { signal: listeners.signal });
    button.setPointerCapture?.(event.pointerId);
  }
  function dragTo(event: PointerEvent) {
    const current = drag.current, bounds = rail.current?.getBoundingClientRect();
    if (!current || current.id !== event.pointerId || !bounds) return;
    if (event.pointerType === "mouse" && !event.buttons) { endDrag(false, true); return; }
    const y = current.rotated ? -event.clientX : event.clientY;
    if (!current.moved && Math.abs(y - current.start) < 6) return;
    const { button } = current, distance = travel(button);
    if (!distance) return;
    current.moved = true;
    event.preventDefault();
    event.stopPropagation();
    button.toggleAttribute("data-dragging", true);
    move(button, (y - current.offset - (current.rotated ? -bounds.right : bounds.top)) / distance);
  }
  function finishDrag(event: PointerEvent) {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    const bounds = current.button.getBoundingClientRect();
    const outside = event.clientX < bounds.left || event.clientX >= bounds.right || event.clientY < bounds.top || event.clientY >= bounds.bottom;
    if (current.moved) event.stopPropagation();
    endDrag(event.type === "pointercancel", outside);
  }
  function endDrag(cancelled: boolean, outside: boolean) {
    const current = drag.current;
    if (!current) return;
    drag.current = null;
    current.listeners.abort();
    const { button } = current;
    button.removeAttribute("data-dragging");
    suppressClick.current = current.moved || cancelled || outside;
    if (current.moved) {
      if (cancelled) move(button, current.previous);
      else save();
    }
    if (button.hasPointerCapture?.(current.id)) button.releasePointerCapture(current.id);
  }
  function clickCapture(event: MouseEvent<HTMLButtonElement>) {
    if (!suppressClick.current || event.detail === 0) return;
    suppressClick.current = false;
    event.preventDefault();
    event.stopPropagation();
  }
  function keyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (!event.altKey || event.ctrlKey || event.metaKey || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
    const distance = travel(event.currentTarget);
    if (!distance) return;
    event.preventDefault();
    event.stopPropagation();
    move(event.currentTarget, position.current + (event.key === "ArrowUp" ? -24 : 24) / distance);
    save();
  }

  return <aside id="tools" ref={rail} hidden={!enabled} className="desktop-drawer-launcher" aria-label={t("settings")}>
    <button type="button" id="tools-toggle" className="desktop-drawer-trigger" aria-label={t("open")} title={t("open")}
      aria-description={t("moveDrawerHandle")} aria-haspopup="dialog" aria-expanded={open} aria-controls="tool-panel"
      style={{ "--drawer-handle-position": position.current } as CSSProperties}
      onPointerDown={startDrag} onClickCapture={clickCapture} onClick={() => { if (enabled) onOpen(); }} onKeyDown={keyDown}>
      <ChevronLeft size={20} strokeWidth={2} aria-hidden="true" />
    </button>
  </aside>;
}
