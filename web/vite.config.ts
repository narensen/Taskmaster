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

const NEXT_PRELOAD_CHUNKS = new Set(["entry", "vendor-react", "shared-core", "next-core"]);

/** Inject modulepreload / style preload links for the Next shell chunks into index.html. */
function preloadNextShell(): Plugin {
  let base = "/";
  return {
    name: "taskmaster-preload-next",
    apply: "build",
    enforce: "post",
    configResolved(config: ResolvedConfig) {
      base = config.base.endsWith("/") ? config.base : `${config.base}/`;
    },
    generateBundle(_options, bundle) {
      const htmlAsset = bundle["index.html"];
      if (!htmlAsset || htmlAsset.type !== "asset" || typeof htmlAsset.source !== "string") return;

      const jsHrefs: string[] = [];
      const cssHrefs = new Set<string>();

      for (const item of Object.values(bundle)) {
        if (item.type === "chunk" && NEXT_PRELOAD_CHUNKS.has(item.name)) {
          jsHrefs.push(`${base}${item.fileName}`);
          if (item.name === "entry") {
            const importedCss = (item as { viteMetadata?: { importedCss?: Set<string> } }).viteMetadata?.importedCss;
            if (importedCss) {
              for (const css of importedCss) cssHrefs.add(`${base}${css}`);
            }
          }
        } else if (item.type === "asset" && item.fileName.endsWith(".css") && /(?:^|\/)entry[-.]/.test(item.fileName)) {
          cssHrefs.add(`${base}${item.fileName}`);
        }
      }

      const html = htmlAsset.source;
      const tags: string[] = [];
      for (const href of jsHrefs) {
        if (!html.includes(href)) tags.push(`    <link rel="modulepreload" crossorigin href="${href}" />`);
      }
      for (const href of cssHrefs) {
        if (!html.includes(href)) tags.push(`    <link rel="preload" as="style" crossorigin href="${href}" />`);
      }
      if (tags.length === 0) return;
      htmlAsset.source = html.replace("</head>", `${tags.join("\n")}\n  </head>`);
    },
  };
}

// `npm run dev` talks to a daemon on this machine: `tm-daemon serve <project>`.
const daemon = process.env.TASKMASTER_DAEMON ?? "http://127.0.0.1:8737";

export default defineConfig({
  plugins: [react(), preloadNextShell(), precompress()],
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
              test: /[\\/]src[\\/](?:api|prefs|remote|desktop|keys|computerSessions|computerStream|fileLinks)\.ts$|[\\/]src[\\/]components[\\/]botWelcome\.ts$|[\\/]node_modules[\\/]lucide-react[\\/]/,
            },
            {
              name: "next-core",
              priority: 10,
              includeDependenciesRecursively: false,
              test: /[\\/]src[\\/]next[\\/]store[\\/]/,
            },
          ],
        },
      },
    },
  },
});
