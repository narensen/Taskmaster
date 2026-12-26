import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { brotliCompressSync, constants as zlibConstants, gzipSync } from "node:zlib";
import { defineConfig, type Plugin, type ResolvedConfig } from "vite";
import react from "@vitejs/plugin-react";

const COMPRESSIBLE = new Set([".js", ".mjs", ".css", ".html", ".svg", ".json", ".webmanifest", ".txt"]);
const NEXT_SESSIONS_ID = "\0taskmaster:next-sessions-cache";

/**
 * `src/next/store/{actions,storeCore}.ts` only import `fetchComputerSessions` and
 * `invalidateComputerSessions` from `src/query.ts`, which otherwise pulls in
 * `@tanstack/react-query` via top-level `new QueryClient(...)`.
 * Remove this once those two helpers live outside `src/query.ts`.
 */
function isolateNextQuery(): Plugin {
  let root = "";
  const norm = (p: string) => p.replace(/\\/g, "/");
  return {
    name: "taskmaster-isolate-next-query",
    enforce: "pre",
    configResolved(config: ResolvedConfig) {
      root = norm(resolve(config.root));
    },
    resolveId(source, importer) {
      if (!importer || !source.startsWith(".")) return null;
      if (!norm(importer).startsWith(`${root}/src/next/`)) return null;
      const target = norm(resolve(dirname(importer), source)).replace(/\.tsx?$/, "");
      return target === `${root}/src/query` ? NEXT_SESSIONS_ID : null;
    },
    load(id) {
      if (id !== NEXT_SESSIONS_ID) return null;
      const apiPath = JSON.stringify(`${root}/src/api.ts`);
      return `
import { api } from ${apiPath};
let sessionsInFlight = null;
let sessionsCached = null;
export function invalidateComputerSessions() {
  sessionsCached = null;
  sessionsInFlight = null;
}
export function fetchComputerSessions(force = false) {
  const now = Date.now();
  if (!force && sessionsCached && now - sessionsCached.at < 1500) return Promise.resolve(sessionsCached.data);
  if (!force && sessionsInFlight) return sessionsInFlight;
  const req = api.computerSessions()
    .then((res) => { if (sessionsInFlight === req) sessionsCached = { at: Date.now(), data: res }; return res; })
    .finally(() => { if (sessionsInFlight === req) sessionsInFlight = null; });
  sessionsInFlight = req;
  return req;
}
`;
    },
  };
}

/** Write .br and .gz neighbours next to text assets so the daemon can serve them precompressed. */
function precompress(): Plugin {
  let outDir = "";
  return {
    name: "taskmaster-precompress",
    apply: "build",
    configResolved(config: ResolvedConfig) {
      outDir = config.build.outDir;
    },
    closeBundle() {
      const visit = (dir: string) => {
        for (const name of readdirSync(dir)) {
          const file = join(dir, name);
          const info = statSync(file);
          if (info.isDirectory()) {
            visit(file);
            continue;
          }
          if (!COMPRESSIBLE.has(extname(name)) || info.size === 0) continue;
          const raw = readFileSync(file);
          writeFileSync(
            `${file}.br`,
            brotliCompressSync(raw, {
              params: {
                [zlibConstants.BROTLI_PARAM_QUALITY]: 6,
                [zlibConstants.BROTLI_PARAM_SIZE_HINT]: raw.length,
              },
            }),
          );
          writeFileSync(`${file}.gz`, gzipSync(raw, { level: 9 }));
        }
      };
      if (outDir) visit(outDir);
    },
  };
}

// `npm run dev` talks to a daemon on this machine: `tm-daemon serve <project>`.
const daemon = process.env.TASKMASTER_DAEMON ?? "http://127.0.0.1:8737";

export default defineConfig({
  plugins: [isolateNextQuery(), react(), precompress()],
  server: { proxy: { "/api": { target: daemon, changeOrigin: true } } },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    sourcemap: false,
    // The files panel, terminals, palette, and shortcuts are imported lazily,
    // so each lands in its own chunk and loads when first shown.
    chunkSizeWarningLimit: 1200,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "vendor-react",
              priority: 30,
              includeDependenciesRecursively: false,
              test: /[\\/]node_modules[\\/](?:react|react-dom|scheduler)[\\/]/,
            },
            {
              name: "vendor-query",
              priority: 20,
              includeDependenciesRecursively: false,
              test: /[\\/]node_modules[\\/]@tanstack[\\/](?:react-query|query-core)[\\/]/,
            },
            {
              name: "vendor-toast",
              priority: 20,
              includeDependenciesRecursively: false,
              test: /[\\/]node_modules[\\/]sonner[\\/]/,
            },
            {
              name: "shared-core",
              priority: 15,
              minShareCount: 2,
              includeDependenciesRecursively: false,
              test: /[\\/]src[\\/](?:api|prefs|remote|desktop|keys|computerStream|fileLinks)\.ts$|[\\/]src[\\/]components[\\/]botWelcome\.ts$|[\\/]node_modules[\\/]lucide-react[\\/]/,
            },
            {
              name: "next-core",
              priority: 10,
              includeDependenciesRecursively: false,
              test: /[\\/]src[\\/]next[\\/]store[\\/]|taskmaster:next-/,
            },
          ],
        },
      },
    },
  },
});
