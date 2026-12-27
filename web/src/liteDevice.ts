type NetworkInfo = { saveData?: boolean; effectiveType?: string };
type NavigatorHints = Navigator & { connection?: NetworkInfo; deviceMemory?: number };

/**
 * Constrained clients (data saver, slow cellular, low-memory/low-core hardware or
 * reduced motion) keep the crisp 2D portraits and skip the Three.js/WebGL chunk.
 */
export function preferLiteAvatars(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    return true;
  }
  if (typeof navigator === "undefined") return false;
  const nav = navigator as NavigatorHints;
  const network = nav.connection;
  if (network?.saveData) return true;
  if (network?.effectiveType && /^(slow-2g|2g|3g)$/.test(network.effectiveType)) return true;
  if (typeof nav.deviceMemory === "number" && nav.deviceMemory <= 2) return true;
  const cores = nav.hardwareConcurrency;
  return typeof cores === "number" && cores > 0 && cores <= 2;
}
