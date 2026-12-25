import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { brotliCompressSync, constants as zlibConstants, gzipSync } from "node:zlib";
import { defineConfig, type Plugin, type ResolvedConfig } from "vite";
import react from "@vitejs/plugin-react";

const COMPRESSIBLE = new Set([".js", ".mjs", ".css", ".html", ".svg", ".json", ".webmanifest", ".txt"]);
const NEXT_SESSIONS_ID = "\0taskmaster:next-sessions-cache";
const NEXT_FILE_LINKS_ID = "\0taskmaster:next-file-links";

/**
 * Keep the new shell free of old-app dependencies pulled in through shared files.
 * `store/` only uses the session cache in `query.ts` (not React Query), and
 * `NextMarkdown` only uses `openLinkedFile` in `fileLinks.ts` (not Radix/Sonner overlay).
 */
function isolateNextShell(): Plugin {
  let root = "";
  const norm = (p: string) => p.replace(/\\/g, "/");
  return {
    name: "taskmaster-isolate-next-shell",
    enforce: "pre",
    configResolved(config: ResolvedConfig) {
      root = norm(resolve(config.root));
    },
    resolveId(source, importer) {
      if (!importer || !source.startsWith(".")) return null;
      const imp = norm(importer);
      if (!imp.startsWith(`${root}/src/next/`)) return null;
      const target = norm(resolve(dirname(importer), source)).replace(/\.tsx?$/, "");
      if (target === `${root}/src/query`) return NEXT_SESSIONS_ID;
      if (target === `${root}/src/fileLinks`) return NEXT_FILE_LINKS_ID;
      return null;
    },
    load(id) {
      if (id === NEXT_SESSIONS_ID) {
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
  if (!force && sessionsCached && now - sessionsCached.at < 1500) {
    return Promise.resolve(sessionsCached.data);
  }
  if (!force && sessionsInFlight) {
    return sessionsInFlight;
  }
  const req = api
    .computerSessions()
    .then((res) => {
      if (sessionsInFlight === req) sessionsCached = { at: Date.now(), data: res };
      return res;
    })
    .finally(() => {
      if (sessionsInFlight === req) sessionsInFlight = null;
    });
  sessionsInFlight = req;
  return req;
}
`;
      }
      if (id === NEXT_FILE_LINKS_ID) {
        const apiPath = JSON.stringify(`${root}/src/api.ts`);
        const storePath = JSON.stringify(`${root}/src/next/store/clientStore.ts`);
        return `
import { api, server, token } from ${apiPath};

function reportError(title, err) {
  const detail = err instanceof Error ? err.message : String(err);
  void import(${storePath}).then(({ store }) => {
    store.pushNotice(detail ? title + ": " + detail : title, "error");
  });
}

export function mobileDownloads() {
  return matchMedia("(max-width: 800px), (pointer: coarse)").matches ||
    /Android|iPhone|iPad|iPod/i.test(navigator.userAgent);
}

export async function downloadPath(raw) {
  let path = raw.trim().replace(/^file:\\/\\//i, "").replace(/(?:#L?\\d+(?:-L?\\d+)?|:\\d+(?::\\d+)?)$/, "");
  try { path = decodeURIComponent(path); } catch {}
  const filename = path.split(/[\\\\/]/).pop() || "download";
  const doc = path.match(/\\/.taskmaster\\/computer-docs\\/([\\w-]+)\\/[^/]+$/);
  const endpoint = doc ? "/api/computer/docs/" + doc[1] + "/download" : "/api/file/raw?path=" + encodeURIComponent(path);
  try {
    const bearer = token();
    const response = await fetch(server() + endpoint, {
      headers: bearer ? { authorization: "Bearer " + bearer } : {},
      redirect: "error",
    });
    if (!response.ok) {
      throw new Error(response.status === 413 ? "This file exceeds the 16 MiB download limit."
        : response.status === 403 ? "Access to this file is restricted."
        : response.status === 401 ? "Sign in again to download files."
        : "Check that the file exists and is accessible on this machine.");
    }
    const url = URL.createObjectURL(await response.blob());
    const link = document.createElement("a");
    link.href = url;
    link.download = filename;
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  } catch (err) {
    reportError("Could not download file", err);
  }
}

export function openLinkedFile(path) {
  if (mobileDownloads()) return void downloadPath(path);
  void api.openComputerFile(path).catch((err) => reportError("Could not open path", err));
}
`;
      }
      return null;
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
  plugins: [isolateNextShell(), react(), precompress()],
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
              test: /[\\/]src[\\/](?:api|prefs|remote|desktop|keys|computerStream)\.ts$|[\\/]src[\\/]components[\\/]botWelcome\.ts$|[\\/]node_modules[\\/]lucide-react[\\/]/,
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
