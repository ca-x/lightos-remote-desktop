// Give the native scrolling surface a transient overlay thumb. Wheel,
// touch, selection and keyboard scrolling still belong to the browser.
export function settingsScrollbar(surface, content, rail) {
  const thumb = rail.firstElementChild;
  let maxScroll = 0, thumbTravel = 0, fadeTimer, drag;

  function sync() {
    maxScroll = surface.scrollHeight - surface.clientHeight;
    const height = rail.parentElement.clientHeight - 8;
    rail.hidden = maxScroll <= 1 || height <= 32;
    if (rail.hidden) return;
    const length = Math.max(28, height * surface.clientHeight / surface.scrollHeight);
    thumbTravel = height - length;
    thumb.style.height = `${length}px`;
    thumb.style.transform = `translateY(${thumbTravel * Math.max(0, Math.min(1, surface.scrollTop / maxScroll))}px)`;
  }

  function show() {
    sync();
    if (rail.hidden) return;
    rail.dataset.visible = "true";
    clearTimeout(fadeTimer);
    if (!drag) fadeTimer = setTimeout(() => { delete rail.dataset.visible; }, 600);
  }

  surface.addEventListener("scroll", show, { passive: true });
  const observer = new ResizeObserver(sync);
  observer.observe(surface);
  observer.observe(content);

  thumb.addEventListener("pointerdown", event => {
    if (event.button !== 0 || event.pointerType === "touch" || thumbTravel <= 0) return;
    event.preventDefault();
    drag = { id: event.pointerId, y: event.clientY, top: surface.scrollTop };
    thumb.setPointerCapture(event.pointerId);
    show();
  });
  thumb.addEventListener("pointermove", event => {
    if (event.pointerId !== drag?.id || thumbTravel <= 0) return;
    surface.scrollTop = drag.top + (event.clientY - drag.y) * maxScroll / thumbTravel;
  });
  function stopDrag(event) {
    if (event.pointerId !== drag?.id) return;
    drag = undefined;
    show();
  }
  thumb.addEventListener("pointerup", stopDrag);
  thumb.addEventListener("pointercancel", stopDrag);
  thumb.addEventListener("lostpointercapture", stopDrag);

  return {
    open() { surface.scrollTop = 0; show(); },
    close() {
      clearTimeout(fadeTimer);
      const pointer = drag?.id;
      drag = undefined;
      if (pointer !== undefined && thumb.hasPointerCapture(pointer)) thumb.releasePointerCapture(pointer);
      delete rail.dataset.visible;
    },
  };
}
