import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { extname, join } from "node:path";
import { brotliCompressSync, constants as zlibConstants, gzipSync } from "node:zlib";
import { defineConfig, type Plugin, type ResolvedConfig } from "vite";
import react from "@vitejs/plugin-react";

const COMPRESSIBLE = new Set([".js", ".mjs", ".css", ".html", ".svg", ".json", ".webmanifest", ".txt"]);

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

function manualChunks(id: string): string | undefined {
  if (!id.includes("node_modules")) return undefined;
  if (id.includes("/react/") || id.includes("/react-dom/") || id.includes("/scheduler/")) {
    return "vendor-react";
  }
  if (id.includes("/@tanstack/react-query") || id.includes("/@tanstack/query-core")) {
    return "vendor-query";
  }
  if (id.includes("/sonner/")) {
    return "vendor-toast";
  }
  return undefined;
}

export default defineConfig({
  plugins: [react(), precompress()],
  server: { proxy: { "/api": { target: daemon, changeOrigin: true } } },
  build: {
    outDir: "dist",
    assetsDir: "assets",
    sourcemap: false,
    // The files panel, terminals, palette, and shortcuts are imported lazily,
    // so each lands in its own chunk and loads when first shown.
    chunkSizeWarningLimit: 1200,
    rollupOptions: {
      output: {
        manualChunks,
      },
    },
  },
});
