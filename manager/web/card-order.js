// Cards stay keyed by device ID. Only move existing nodes, so previews, menus
// and in-flight device operations survive a reorder or a background refresh.
export function enableCardOrder(grid, copy, closeMenu, refresh) {
  const error = document.getElementById("order-error");
  const header = document.querySelector("header");
  document.getElementById("order-hint").textContent = copy.orderHint;
  let confirmed = [], drag = null, saving = false;
  const list = () => Array.from(grid.children);
  const clamp = (value, max) => Math.max(0, Math.min(value, max));

  function arrange(cards) {
    const focused = document.activeElement;
    cards.forEach((card, i) => {
      if (grid.children[i] !== card) grid.insertBefore(card, grid.children[i]);
    });
    if (grid.contains(focused) && document.activeElement !== focused) focused.focus({ preventScroll: true });
  }

  function sync(cards) {
    // Allow status updates while dragging, but never move a slot under the
    // pointer. A membership change invalidates the gesture.
    if (drag && (cards.length !== confirmed.length || !drag.card.isConnected ||
        confirmed.some(card => !card.isConnected))) cancel();
    for (const card of cards) {
      card.parts.identity.tabIndex = cards.length > 1 ? 0 : -1;
    }
    if (drag || saving) return;
    confirmed = cards;
    arrange(cards);
  }

  async function persist() {
    const ordered = list();
    if (ordered.every((card, i) => card === confirmed[i])) return;
    saving = true;
    error.hidden = true;
    try {
      const body = JSON.stringify({ ids: ordered.map(card => card.target.id) });
      const response = await fetch("/api/target-order", {
        method: "PUT", credentials: "same-origin", headers: { "Content-Type": "application/json" },
        body, keepalive: body.length < 65536, signal: AbortSignal.timeout(8000),
      });
      if (response.redirected || !response.ok) throw Error();
      confirmed = ordered;
    } catch {
      arrange(confirmed.filter(card => card.isConnected));
      error.textContent = copy.orderFailed;
      error.hidden = false;
    } finally {
      saving = false;
      refresh();
    }
  }

  function move(card, index) {
    const target = grid.children[index];
    if (!target || target === card) return;
    const forward = card.compareDocumentPosition(target) & Node.DOCUMENT_POSITION_FOLLOWING;
    grid.insertBefore(card, forward ? target.nextSibling : target);
  }

  function columns() {
    return getComputedStyle(grid).gridTemplateColumns.split(" ").length;
  }

  // Measure the original grid slots, independent of the card's visual offset.
  function place() {
    const { card, x, y, grabX, grabY } = drag;
    const bounds = grid.getBoundingClientRect();
    const cols = columns(), rows = Math.ceil(grid.childElementCount / cols);
    const gap = parseFloat(getComputedStyle(grid).gap);
    const col = clamp(Math.floor((x - bounds.left + gap / 2) * cols / (bounds.width + gap)), cols - 1);
    const row = clamp(Math.floor((y - bounds.top + gap / 2) * rows / (bounds.height + gap)), rows - 1);
    move(card, Math.min(row * cols + col, grid.childElementCount - 1));
    const left = clamp(x - bounds.left - grabX, bounds.width - card.offsetWidth);
    const top = clamp(y - bounds.top - grabY, bounds.height - card.offsetHeight);
    card.style.transform = `translate(${left - card.offsetLeft}px, ${top - card.offsetTop}px)`;
  }

  function scrollAtEdge() {
    drag.frame = 0;
    const delta = clamp(drag.y - innerHeight + 60, 60) - clamp(header.getBoundingClientRect().bottom + 60 - drag.y, 60);
    if (!delta) return;
    const before = scrollY;
    window.scrollBy(0, Math.sign(delta) * Math.ceil(Math.abs(delta) / 4));
    if (before !== scrollY) {
      place();
      drag.frame = requestAnimationFrame(scrollAtEdge);
    }
  }

  function finish(commit) {
    if (!drag) return;
    const { id, card, frame, active } = drag;
    drag = null;
    cancelAnimationFrame(frame);
    if (grid.hasPointerCapture(id)) grid.releasePointerCapture(id);
    grid.classList.remove("reordering");
    card.classList.remove("dragging");
    card.style.removeProperty("transform");
    if (!active) return;
    if (commit) void persist();
    else arrange(confirmed.filter(item => item.isConnected));
  }
  const cancel = () => finish(false);

  grid.addEventListener("pointerdown", event => {
    const handle = event.target.closest(".device-identity");
    if (!handle || drag || saving || grid.childElementCount < 2 || !event.isPrimary || event.button !== 0) return;
    event.preventDefault();
    closeMenu();
    const card = handle.closest(".device-card"), box = card.getBoundingClientRect();
    const { pointerId: id, clientX: x, clientY: y } = event;
    grid.setPointerCapture(id);
    drag = { id, card, x, y, grabX: x - box.left, grabY: y - box.top, active: false, frame: 0 };
  });
  grid.addEventListener("pointermove", event => {
    if (drag?.id !== event.pointerId) return;
    if (!drag.active) {
      if (Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 6) return;
      drag.active = true;
      grid.classList.add("reordering");
      drag.card.classList.add("dragging");
    }
    drag.x = event.clientX;
    drag.y = event.clientY;
    place();
    if (!drag.frame) drag.frame = requestAnimationFrame(scrollAtEdge);
  });
  grid.addEventListener("pointerup", event => {
    if (drag?.id === event.pointerId) finish(true);
  });
  for (const type of ["pointercancel", "lostpointercapture"]) {
    grid.addEventListener(type, event => { if (drag?.id === event.pointerId) cancel(); });
  }
  window.addEventListener("blur", cancel);
  window.addEventListener("keydown", event => { if (event.key === "Escape") cancel(); });
  grid.addEventListener("keydown", event => {
    const handle = event.target.closest(".device-identity");
    if (!handle || drag || event.altKey || event.ctrlKey || event.metaKey || !event.key.startsWith("Arrow")) return;
    event.preventDefault();
    if (saving) return;
    const card = handle.closest(".device-card");
    const cols = columns();
    const delta = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -cols, ArrowDown: cols }[event.key];
    move(card, list().indexOf(card) + delta);
    handle.focus();
    void persist();
  });
  return { sync, cancel };
}
