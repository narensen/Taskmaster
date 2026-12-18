type Size = { width: number; height: number };

// One armed tap × one rendered image. Never send a tap in the letterbox.
export function desktopPoint(view: Size, image: Size, x: number, y: number) {
  if (![view.width, view.height, image.width, image.height].every(n => Number.isFinite(n) && n > 0)) return null;
  const scale = Math.min(view.width / image.width, view.height / image.height);
  const width = image.width * scale;
  const height = image.height * scale;
  const u = (x - (view.width - width) / 2) / width;
  const v = (y - (view.height - height) / 2) / height;
  if (!(u >= 0 && u <= 1 && v >= 0 && v <= 1)) return null;
  return { x: Math.round(u * 999), y: Math.round(v * 999) };
}

export const PREVIEW_FRESH_MS = 6000;

export function freshDesktopFrame(requestedAt: number, now: number) {
  return requestedAt > 0 && now >= requestedAt && now - requestedAt < PREVIEW_FRESH_MS;
}
