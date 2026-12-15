export const LEGACY_SCALES = [3, 2.5, 2, 1.5, 1] as const;
export const CAPTURE_SCALES = [3, 2.75, 2.5, 2.25, 2, 1.75, 1.5, 1.25, 1] as const;

// Pair capture pixels with compositor scale so sharper text keeps its logical
// size. Quarter scales need eight logical pixels for even encoder dimensions.
export function captureResolution(cssWidth: number, cssHeight: number, pixelRatio: number, scales: readonly number[] = CAPTURE_SCALES) {
  const ratio = Number.isFinite(pixelRatio) ? Math.max(1, pixelRatio) : 1;
  for (const scale of CAPTURE_SCALES) {
    if (scale > ratio || !scales.includes(scale)) continue;
    const step = Number.isInteger(scale) ? 2 : Number.isInteger(scale * 2) ? 4 : 8;
    const logicalWidth = Math.max(320, Math.floor(cssWidth / step) * step);
    const logicalHeight = Math.max(200, Math.floor(cssHeight / step) * step);
    const width = logicalWidth * scale, height = logicalHeight * scale;
    if (width <= 3840 && height <= 2160) return { width, height, scale };
  }
  return { width: Math.min(3840, Math.max(320, Math.floor(cssWidth / 2) * 2)), height: Math.min(2160, Math.max(200, Math.floor(cssHeight / 2) * 2)), scale: 1 };
}

// Match the viewer's aspect first. A small window should show a scaled
// workspace, not make applications lay out for a phone-sized Mac/PC.
export function sharedDesktopResolution(cssWidth: number, cssHeight: number, pixelRatio: number, macOS: boolean, outputScale = 1) {
  const long = Math.max(cssWidth, cssHeight), short = Math.min(cssWidth, cssHeight);
  // A portrait phone with the trackpad open can be nearly square. Keep
  // at least a normal browser window's width, even in that layout.
  const workspace = Math.max(1, 1024 / cssWidth, Math.min(1440 / long, 900 / short), 720 / short);
  // Windows changes display pixels and keeps its own DPI setting. macOS can
  // choose a backing density independently of the logical workspace.
  const dpi = !macOS && Number.isFinite(outputScale) ? Math.max(1, outputScale) : 1;
  const factor = Math.min(workspace * dpi, 3840 / cssWidth, 2160 / cssHeight);
  const width = Math.max(320, Math.round(cssWidth * factor / 2) * 2);
  const height = Math.max(200, Math.round(cssHeight * factor / 2) * 2);
  const scale = macOS && pixelRatio >= 1.5 && width <= 1920 && height <= 1080 ? 2 : 1;
  return { width: width * scale, height: height * scale, scale };
}

// A video limit only affects encoding. Capture resolution and compositor scale
// remain independent, including on physical desktops.
export function encodingBounds(cssWidth: number, cssHeight: number, pixelRatio: number) {
  if (!Number.isFinite(cssWidth) || !Number.isFinite(cssHeight) || cssWidth <= 0 || cssHeight <= 0) return null;
  const ratio = Number.isFinite(pixelRatio) && pixelRatio > 0 ? pixelRatio : 1;
  let width = Math.min(8192, Math.max(1, Math.ceil(cssWidth * ratio)));
  let height = Math.min(8192, Math.max(1, Math.ceil(cssHeight * ratio)));
  const areaScale = Math.min(1, Math.sqrt(33554432 / (width * height)));
  width = Math.max(1, Math.floor(width * areaScale));
  height = Math.max(1, Math.floor(height * areaScale));
  return { width, height };
}
