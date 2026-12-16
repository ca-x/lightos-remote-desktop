import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

// WebShell's meter measures the browser's animation cadence, including
// static content. These counters must never drive remote encoding or input.
export function PerformanceMeter() {
  const { t } = useTranslation();
  const container = useRef<HTMLDivElement>(null);
  const [rates, setRates] = useState<{ fps: number; hz: number } | null>(null);

  useEffect(() => {
    const node = container.current;
    if (!node) return;
    let visible = false, disposed = false;
    let frame: number | null = null;
    let last = 0, start = 0, warmup = 12, count = 0;
    const intervals: number[] = [];

    function stop() {
      if (frame !== null) cancelAnimationFrame(frame);
      frame = null;
      intervals.length = 0;
      count = last = start = 0;
      warmup = 12;
    }
    function sample(time: number) {
      frame = null;
      if (disposed || !visible || document.hidden) return;
      if (last && time - last >= 1000) {
        stop();
        setRates(null);
      }
      if (last && time > last) {
        intervals.push(time - last);
        if (intervals.length > 90) intervals.shift();
      }
      last = time;
      if (warmup > 0) {
        warmup--;
        start = time;
      } else {
        count++;
        const elapsed = time - start;
        if (elapsed >= 500 && intervals.length) {
          const middle = [...intervals].sort((a, b) => a - b)[Math.floor(intervals.length / 2)];
          const fps = Math.min(120, Math.round(count * 1000 / elapsed));
          const hz = Math.round(1000 / middle);
          setRates(old => old?.fps === fps && old.hz === hz ? old : { fps, hz });
          count = 0;
          start = time;
        }
      }
      frame = requestAnimationFrame(sample);
    }
    function update() {
      if (disposed) return;
      if (!visible || document.hidden) {
        stop();
        setRates(null);
      } else if (frame === null) {
        frame = requestAnimationFrame(sample);
      }
    }
    const observer = typeof IntersectionObserver === "function" ? new IntersectionObserver(([entry]) => {
      visible = !!entry?.isIntersecting;
      update();
    }) : null;
    if (observer) observer.observe(node);
    else { visible = true; update(); }
    document.addEventListener("visibilitychange", update);
    return () => {
      disposed = true;
      stop();
      observer?.disconnect();
      document.removeEventListener("visibilitychange", update);
    };
  }, []);

  return <div className="fps-meter" ref={container} aria-live="off" title={t("frameMeterHint")}>
    <span>{t("viewerRate")} <b>{rates?.fps ?? "--"} FPS</b></span>
    <span>{t("screenRate")} <b>{rates?.hz ?? "--"} Hz</b></span>
  </div>;
}
