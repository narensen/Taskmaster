import {
  AdditiveBlending, BufferAttribute, BufferGeometry, CanvasTexture, Color, DynamicDrawUsage, InstancedMesh, Matrix4, Mesh, MeshStandardMaterial, NormalBlending,
  PlaneGeometry, Points, Quaternion, RepeatWrapping, ShaderMaterial, SRGBColorSpace, Vector3,
} from "three";
import { RoundedBoxGeometry } from "three/examples/jsm/geometries/RoundedBoxGeometry.js";

/** One clock for the wind, the water, the stars and the motes. Moving any of them is one number per frame. */
export const clock = { value: 0 };

/** Wind in what grows, and slow light on the water. All of it happens on the graphics card. */
export function breeze(m: MeshStandardMaterial) {
  m.onBeforeCompile = (shader) => {
    shader.uniforms.uTime = clock;
    shader.vertexShader = shader.vertexShader
      .replace("#include <common>", "#include <common>\nattribute float sway;\nuniform float uTime;\nvarying float vWet;\nvarying vec3 vAt;")
      .replace("#include <begin_vertex>", `#include <begin_vertex>
        vWet = sway < 0.0 ? 1.0 : 0.0;
        vAt = position;
        if (sway > 0.0) {
          float gust = sin(uTime * 1.3 + position.x * 1.6 + position.z) * 0.6 + sin(uTime * 2.9 + position.z * 3.1) * 0.25;
          transformed.x += gust * sway * 0.55;
          transformed.z += gust * sway * 0.22;
        }`);
    shader.fragmentShader = shader.fragmentShader
      .replace("#include <common>", "#include <common>\nuniform float uTime;\nvarying float vWet;\nvarying vec3 vAt;")
      .replace("#include <color_fragment>", `#include <color_fragment>
        if (vWet > 0.5) {
          float r = length(vAt.xz);
          float wave = sin(r * 15.0 - uTime * 1.1 + sin(atan(vAt.z, vAt.x) * 7.0 + uTime * 0.35) * 1.5);
          diffuseColor.rgb = mix(diffuseColor.rgb, vec3(1.0), smoothstep(0.82, 1.0, wave) * 0.26);
        }`)
      .replace("#include <roughnessmap_fragment>", "#include <roughnessmap_fragment>\nroughnessFactor = mix(roughnessFactor, 0.16, vWet);");
  };
  return m;
}

const quad = new PlaneGeometry(2, 2);

/** The sun or the moon: one square, with a clean edge and a halo at any size. */
export class Lamp {
  readonly mesh: Mesh<PlaneGeometry, ShaderMaterial>;
  constructor() {
    this.mesh = new Mesh(quad, new ShaderMaterial({
      uniforms: { tint: { value: new Color() }, halo: { value: 0.4 }, moon: { value: 0 } },
      vertexShader: "varying vec2 p; void main() { p = position.xy * 4.0; gl_Position = projectionMatrix * modelViewMatrix * vec4(position * 4.0, 1.0); }",
      fragmentShader: `varying vec2 p; uniform vec3 tint; uniform float halo; uniform float moon;
        float pit(vec2 at, float r) { return 1.0 - smoothstep(r - 0.05, r, length(p - at)); }
        void main() {
          float d = length(p);
          float w = fwidth(d);
          float disc = 1.0 - smoothstep(1.0 - w, 1.0 + w, d);
          float glow = pow(max(0.0, 1.0 - (d - 1.0) / 3.0), 3.0) * halo * step(1.0 - w, d);
          vec3 c = tint;
          c *= 1.0 - moon * 0.1 * max(max(pit(vec2(-0.35, 0.3), 0.26), pit(vec2(0.32, -0.12), 0.34)), max(pit(vec2(-0.2, -0.45), 0.2), pit(vec2(0.3, 0.52), 0.13)));
          c = mix(c, vec3(1.0), (1.0 - moon) * 0.35 * (1.0 - smoothstep(0.0, 1.0, d)));
          gl_FragColor = vec4(c, max(disc, glow));
          #include <colorspace_fragment>
        }`,
      transparent: true, depthWrite: false,
    }));
    this.mesh.renderOrder = -5;
  }
  dress(tint: string, halo: number, moon: boolean) {
    const u = this.mesh.material.uniforms;
    (u.tint!.value as Color).set(tint);
    u.halo!.value = halo;
    u.moon!.value = moon ? 1 : 0;
  }
}

function dots(n: number, at: (i: number) => [number, number, number], vertex: string, fragment: string, additive: boolean) {
  const g = new BufferGeometry();
  const p = new Float32Array(n * 3);
  const seed = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    p.set(at(i), i * 3);
    seed[i] = Math.random();
  }
  g.setAttribute("position", new BufferAttribute(p, 3));
  g.setAttribute("seed", new BufferAttribute(seed, 1));
  const m = new ShaderMaterial({
    uniforms: { uTime: clock, size: { value: 1 }, tint: { value: new Color("#ffffff") }, much: { value: 1 } },
    vertexShader: `attribute float seed; uniform float uTime; uniform float size; varying float shine; ${vertex}`,
    fragmentShader: `uniform vec3 tint; uniform float much; varying float shine; void main() { float d = length(gl_PointCoord - 0.5) * 2.0; ${fragment}\n#include <colorspace_fragment>\n}`,
    transparent: true, depthWrite: false, blending: additive ? AdditiveBlending : NormalBlending,
  });
  const points = new Points(g, m);
  points.frustumCulled = false;
  return points;
}

export function stars() {
  const s = dots(170, () => [Math.random() * 2 - 1, 1 - Math.random() ** 1.5 * 1.7, 0],
    `void main() { float near = pow(seed, 6.0); shine = (0.35 + 0.65 * near) * (0.72 + 0.28 * sin(uTime * (0.5 + seed * 1.4) + seed * 60.0)) * smoothstep(-0.75, 0.5, position.y);
      gl_Position = vec4(position.xy, 0.9999, 1.0); gl_PointSize = size * (1.5 + near * 2.4); }`,
    "gl_FragColor = vec4(tint, (1.0 - smoothstep(0.35, 1.0, d)) * shine * much);", false);
  s.renderOrder = -10;
  return s;
}

/** Pollen by day, fireflies after dark. */
export function motes() {
  return dots(26, () => {
    const a = Math.random() * 6.28;
    const d = 0.7 + Math.random() * 2.2;
    return [Math.cos(a) * d, 0.25 + Math.random() * 2.1, Math.sin(a) * d];
  }, `void main() { float t = uTime * (0.16 + seed * 0.2) + seed * 40.0;
      vec3 p = position + vec3(sin(t * 1.3) * 0.4, sin(t * 1.9 + seed * 9.0) * 0.22, cos(t) * 0.4);
      shine = pow(0.5 + 0.5 * sin(uTime * (0.7 + seed) + seed * 50.0), 2.0);
      vec4 mv = modelViewMatrix * vec4(p, 1.0); gl_Position = projectionMatrix * mv; gl_PointSize = size * (0.6 + seed * 0.6) * 34.0 / -mv.z; }`,
    "gl_FragColor = vec4(tint, (pow(max(0.0, 1.0 - d), 2.2) * 0.8 + (1.0 - smoothstep(0.12, 0.3, d))) * shine * much);", false);
}

/** The soft dark patch under a bot. It shrinks and fades as the bot leaves the ground. */
export function contact(tint = "#1a0d14", much = 0.4) {
  const m = new Mesh(quad, new ShaderMaterial({
    uniforms: { much: { value: much }, tint: { value: new Color(tint) } },
    vertexShader: "varying vec2 p; void main() { p = position.xy; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }",
    fragmentShader: "varying vec2 p; uniform float much; uniform vec3 tint; void main() { float d = max(0.0, 1.0 - length(p)); gl_FragColor = vec4(tint, d * d * (3.0 - 2.0 * d) * much);\n#include <colorspace_fragment>\n }",
    transparent: true, depthWrite: false, polygonOffset: true, polygonOffsetFactor: -2,
  }));
  m.rotation.x = -Math.PI / 2;
  m.position.y = 0.008;
  return m;
}

/** Rows that scroll by while a bot works. A pattern, not a claim about what is on the real screen. */
export function screenPattern() {
  const c = document.createElement("canvas");
  c.width = 128;
  c.height = 160;
  const x = c.getContext("2d")!;
  x.fillStyle = "#8d8d8d";
  x.fillRect(0, 0, 128, 160);
  const wide = [84, 60, 96, 42, 72, 90, 34, 66];
  wide.forEach((w, i) => {
    x.fillStyle = i % 3 === 0 ? "#ffffff" : "#d4d4d4";
    x.beginPath();
    x.roundRect(14 + (i % 4 === 2 ? 14 : 0), 7 + i * 20, w * 0.95, 7, 3.5);
    x.fill();
  });
  const t = new CanvasTexture(c);
  t.colorSpace = SRGBColorSpace;
  t.wrapT = RepeatWrapping;
  t.repeat.set(1, 0.62);
  return t;
}

/** Paper scraps for finished work. Each flight is worked out from its start, so nothing piles up. */
export class Confetti {
  readonly mesh: InstancedMesh;
  private readonly start = new Vector3();
  private readonly speed: Vector3[] = [];
  private readonly spin: Vector3[] = [];
  private readonly m = new Matrix4();
  private readonly q = new Quaternion();
  private readonly p = new Vector3();
  private readonly s = new Vector3();
  private readonly axis = new Vector3();
  private at = -10;
  private static readonly N = 46;

  constructor() {
    this.mesh = new InstancedMesh(new RoundedBoxGeometry(0.085, 0.012, 0.055, 1, 0.005), new MeshStandardMaterial({ roughness: 0.6 }), Confetti.N);
    this.mesh.instanceMatrix.setUsage(DynamicDrawUsage);
    this.mesh.visible = false;
    this.mesh.frustumCulled = false;
    for (let i = 0; i < Confetti.N; i++) this.mesh.setColorAt(i, new Color("#ffffff"));
  }

  throw(from: Vector3, accent: string, now: number) {
    this.at = now;
    this.start.copy(from);
    const looks = [new Color(accent), new Color(accent).lerp(new Color("#ffffff"), 0.55), new Color("#ffd257"), new Color("#fffaf0")];
    for (let i = 0; i < Confetti.N; i++) {
      const a = Math.random() * 6.28;
      const out = 0.8 + Math.random() * 2.8;
      this.speed[i] = new Vector3(Math.cos(a) * out, 3 + Math.random() * 2.2, Math.sin(a) * out);
      this.spin[i] = new Vector3(Math.random() * 9 - 4, Math.random() * 7, Math.random() * 9 - 4);
      this.mesh.setColorAt(i, looks[i % looks.length]!);
    }
    this.mesh.instanceColor!.needsUpdate = true;
  }

  /** True while scraps are in the air. */
  step(now: number): boolean {
    const t = now - this.at;
    this.mesh.visible = t >= 0 && t <= 2.2;
    // Thrown, but still waiting for the bot to leave the ground.
    if (!this.mesh.visible) return t < 0;
    const { m, q, p, s, axis } = this;
    // Paper slows down in the air: the way it goes is dragged towards a slow fall.
    const k = (1 - Math.exp(-2.6 * t)) / 2.6;
    for (let i = 0; i < Confetti.N; i++) {
      const v = this.speed[i]!;
      p.set(this.start.x + v.x * k + Math.sin(t * 5 + i) * 0.05 * t, this.start.y + (v.y + 1.1) * k - 1.1 * t, this.start.z + v.z * k);
      const r = this.spin[i]!;
      q.setFromAxisAngle(axis.copy(r).normalize(), r.length() * t);
      s.setScalar(Math.min(1, t * 9) * Math.min(1, (2.2 - t) * 2.6));
      this.mesh.setMatrixAt(i, m.compose(p, q, s));
    }
    this.mesh.instanceMatrix.needsUpdate = true;
    return true;
  }
}
