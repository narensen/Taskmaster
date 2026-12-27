/** Whether the 3D world should run here. Asked once, with a context that is given back at once. */

const KEY = "taskmaster.next.world";
export type WorldPref = "on" | "off";
const listeners = new Set<() => void>();

export function worldPref(): WorldPref | null {
  try {
    const v = localStorage.getItem(KEY);
    return v === "on" || v === "off" ? v : null;
  } catch {
    return null;
  }
}

export function setWorldPref(v: WorldPref) {
  try {
    localStorage.setItem(KEY, v);
  } catch {
    // Kept for this visit only.
  }
  answer = null;
  for (const l of listeners) l();
}

export function subscribeWorld(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

let failed = false;
export function worldFailed() {
  failed = true;
  answer = null;
  for (const l of listeners) l();
}

let answer: boolean | null = null;
export function worldRuns(): boolean {
  if (answer !== null) return answer;
  const pref = worldPref();
  if (failed || pref === "off" || typeof document === "undefined") return (answer = false);
  const gl = document.createElement("canvas").getContext("webgl2");
  if (!gl) return (answer = false);
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const card = String(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER));
  gl.getExtension("WEBGL_lose_context")?.loseContext();
  // Drawn by the processor it would only slow the page down.
  return (answer = pref === "on" || !/swiftshader|llvmpipe|softpipe|software/i.test(card));
}
