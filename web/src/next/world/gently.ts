import type { Camera, Object3D, Scene, WebGLRenderer } from "three";

const breath = () => new Promise<void>((go) => setTimeout(go, 0));

/**
 * Gets every shader of a scene ready, with a breath after each part. All at once this held the page for a quarter
 * of a second. WebKit does the work only when it is asked about a shader, so each one is asked about here
 * and not in the first picture.
 */
export async function compileGently(gl: WebGLRenderer, scene: Scene, camera: Camera, within: <T>(fn: () => T) => T = (fn) => fn()): Promise<void> {
  const parts: Object3D[] = scene.children.filter((o) => !("isLight" in o));
  for (const part of parts) {
    const had = gl.info.programs?.length ?? 0;
    within(() => gl.compile(part, camera, scene));
    if ((gl.info.programs?.length ?? 0) > had) await breath();
  }
  const ctx = gl.getContext();
  for (const each of (gl.info.programs ?? []).slice()) {
    const program = (each as unknown as { program: WebGLProgram }).program;
    if (asked.has(program)) continue;
    asked.add(program);
    if (ctx.isProgram(program)) ctx.getProgramParameter(program, ctx.LINK_STATUS);
    await breath();
  }
}
const asked = new WeakSet<WebGLProgram>();
