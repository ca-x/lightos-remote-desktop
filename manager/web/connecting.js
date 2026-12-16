// A rotating Fibonacci sphere, following MoxChat's native WebApp indicator.
// Both pages use wall time so the rotation follows through the redirect.
const axis = [0.22, 0.78, -0.58];
const length = Math.hypot(...axis);
const [u, v, w] = axis.map(n => n / length);
const points = Array.from({length: 30}, (_, i) => {
  const y = (14.5 - i) / 15;
  const r = Math.sqrt(1 - y*y), angle = Math.PI * (3 - Math.sqrt(5)) * i;
  const x = Math.cos(angle)*r, z = Math.sin(angle)*r;
  return [x, y, z, v*z - w*y, w*x - u*z, u*y - v*x, x*u + y*v + z*w];
});

export function animateConnection(canvas) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return () => {};
  const motion = matchMedia("(prefers-reduced-motion: reduce)");
  const size = Math.round(84 * (window.devicePixelRatio || 1));
  canvas.width = canvas.height = size;
  ctx.setTransform(size/84, 0, 0, size/84, size/2, size/2);
  let frame;
  function paint() {
    const time = motion.matches ? 0 : (performance.timeOrigin + performance.now()) / 1000;
    const c = Math.cos(1.35*time), s = Math.sin(1.35*time);
    const lx = 0.8*Math.cos(time*Math.PI/0.3), ly = 0.8*Math.sin(time*Math.PI/0.3);
    ctx.clearRect(-42, -42, 84, 84);
    ctx.fillStyle = "#fff";
    for (const [a,b,d,p,q,r,t] of points) {
      const h = t*(1-c);
      const z = c*d + s*r + h*w;
      if (z <= -0.12) continue;
      const x = c*a + s*p + h*u, y = c*b + s*q + h*v;
      const bright = Math.max(0, x*lx + y*ly + 0.6*z) ** 4;
      const depth = Math.max(0,z);
      ctx.globalAlpha = (0.38 + 0.33*depth + 0.29*bright) * Math.min(1,(z+0.12)/0.24);
      ctx.beginPath();
      ctx.arc(x*16, y*16, 1.35 + 0.48*depth + 0.2*bright, 0, Math.PI*2);
      ctx.fill();
    }
    if (!motion.matches && !document.hidden) frame = requestAnimationFrame(paint);
  }
  function refresh() { cancelAnimationFrame(frame); paint(); }
  motion.addEventListener("change", refresh);
  document.addEventListener("visibilitychange", refresh);
  paint();
  return () => {
    cancelAnimationFrame(frame);
    motion.removeEventListener("change", refresh);
    document.removeEventListener("visibilitychange", refresh);
  };
}
