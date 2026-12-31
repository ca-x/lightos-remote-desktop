import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ConnectionReading, MeterListeners } from "./types";

export const MeterContext = createContext<MeterListeners | null>(null);

// The drawer and the overlay share the client's existing sample interval.
// A closed drawer, an off-screen row or a hidden tab has no subscription.
function useReading(view: keyof MeterListeners) {
  const listeners = useContext(MeterContext)?.[view];
  const container = useRef<HTMLDivElement>(null);
  const [reading, setReading] = useState<ConnectionReading>({});
  useEffect(() => {
    const node = container.current;
    if (!node || !listeners) return;
    let visible = typeof IntersectionObserver !== "function";
    function update() {
      if (visible && !document.hidden) listeners?.add(setReading);
      else {
        listeners?.delete(setReading);
        setReading({});
      }
    }
    const observer = visible ? null : new IntersectionObserver(([entry]) => {
      visible = !!entry?.isIntersecting;
      update();
    });
    observer?.observe(node);
    document.addEventListener("visibilitychange", update);
    update();
    return () => {
      observer?.disconnect();
      listeners.delete(setReading);
      document.removeEventListener("visibilitychange", update);
    };
  }, [listeners]);
  return { container, reading };
}

export function PerformanceMeter() {
  const { t } = useTranslation();
  const { container, reading } = useReading("details");
  return <div className="fps-meter" ref={container} aria-live="off" title={t("frameMeterHint")}>
    <span>{t("viewerRate")} <b>{reading.fps ?? "--"} FPS</b></span>
    <span>{t("screenRate")} <b>{reading.hz ?? "--"} Hz</b></span>
  </div>;
}

export function ConnectionOverlay() {
  const { t } = useTranslation();
  const { container, reading } = useReading("overlay");

  // Keep the panel inside the visible picture, including letterboxed and
  // original-size desktops. The mobile chrome already rotates with the image.
  useLayoutEffect(() => {
    const node = container.current;
    const canvas = document.getElementById("desktop");
    const viewport = document.getElementById("viewport");
    if (!node || !canvas || !viewport) return;
    function place() {
      if (!node || !canvas || !viewport) return;
      const rect = canvas.getBoundingClientRect();
      const rotated = viewport.classList.contains("picture-rotated");
      node.style.setProperty("--info-inset-x", Math.max(0, rotated ? innerHeight - rect.bottom : innerWidth - rect.right) + "px");
      node.style.setProperty("--info-inset-y", Math.max(0, rotated ? innerWidth - rect.right : rect.top) + "px");
    }
    const observer = typeof ResizeObserver === "function" ? new ResizeObserver(place) : null;
    observer?.observe(canvas);
    observer?.observe(viewport);
    window.addEventListener("resize", place);
    viewport.addEventListener("scroll", place, {passive: true});
    place();
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", place);
      viewport.removeEventListener("scroll", place);
    };
  }, [container]);

  // Only this display substitutes the screen cadence on a static picture.
  // Raw counters, diagnostics and adaptive delivery retain their real values.
  const fps = reading.fps || reading.hz;
  return <div ref={container} className="connection-overlay" role="group" aria-label={t("connectionInfo")} aria-live="off">
    <span>{t("pictureRate")}</span><b>{fps ?? "—"} <small>FPS</small></b>
    <span>{t("displayRate")}</span><b>{reading.hz ?? "—"} <small>Hz</small></b>
    <span>{t("networkDelay")}</span><b>{reading.rtt ?? "—"} <small>ms</small></b>
  </div>;
}
