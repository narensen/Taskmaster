import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { brotliCompressSync, constants as zlibConstants, gzipSync } from "node:zlib";
import { defineConfig, type IndexHtmlTransformContext, type Plugin, type ResolvedConfig } from "vite";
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
import { store } from ${storePath};

function reportError(title, err) {
  const detail = err instanceof Error ? err.message : String(err);
  store.pushNotice(detail ? title + ": " + detail : title, "error");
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

/**
 * Inject a tiny inline head script that chooses the right route bundle before
 * any module script runs. Preloads the route's JS chunks, stylesheet, and
 * Latin Geist font, and starts `/api/bots` and `/api/computer/sessions` early
 * on signed-in new-shell routes.
 */
function routePreload(): Plugin {
  const SETTINGS_SECTIONS: Record<string, string> = {
    engines: "/src/next/settings/EnginesSection.tsx",
    connections: "/src/next/settings/ConnectionsSection.tsx",
    devices: "/src/next/settings/DevicesSection.tsx",
    voice: "/src/next/settings/VoiceSection.tsx",
    "check-ins": "/src/next/settings/CheckinsSection.tsx",
    memory: "/src/next/settings/MemorySection.tsx",
    appearance: "/src/next/settings/AppearanceSection.tsx",
    advanced: "/src/next/settings/AdvancedSection.tsx",
  };
  return {
    name: "taskmaster-route-preload",
    apply: "build",
    transformIndexHtml: {
      order: "post",
      handler(html: string, ctx: IndexHtmlTransformContext) {
        const bundle = ctx.bundle;
        if (!bundle) return html;
        type BundleChunk = {
          type: "chunk";
          fileName: string;
          facadeModuleId?: string | null;
          imports: string[];
          viteMetadata?: { importedCss?: Set<string> };
        };
        const norm = (p: string) => p.replace(/\\/g, "/");
        const findChunk = (suffix: string): BundleChunk | undefined => {
          for (const item of Object.values(bundle)) {
            if (item.type === "chunk" && item.facadeModuleId && norm(item.facadeModuleId).endsWith(suffix)) {
              return item as unknown as BundleChunk;
            }
          }
          return undefined;
        };
        const collect = (entryFile: string, skip?: Set<string>) => {
          const js = new Set<string>();
          const css = new Set<string>();
          const seen = new Set<string>();
          const visit = (fileName: string) => {
            if (seen.has(fileName)) return;
            seen.add(fileName);
            const item = bundle[fileName];
            if (!item || item.type !== "chunk") return;
            const chunk = item as unknown as BundleChunk;
            if (!skip?.has(fileName)) js.add(fileName);
            if (chunk.viteMetadata?.importedCss) {
              for (const c of chunk.viteMetadata.importedCss) css.add(c);
            }
            for (const imp of chunk.imports) visit(imp);
          };
          visit(entryFile);
          return { js: [...js], css: [...css] };
        };

        const indexChunk = findChunk("/index.html");
        const skipIndex = new Set<string>(indexChunk ? [indexChunk.fileName] : []);
        const nextEntry = findChunk("/src/next/entry.tsx");
        const legacyEntry = findChunk("/src/legacyEntry.tsx");
        if (!nextEntry || !legacyEntry) return html;

        const nextDeps = collect(nextEntry.fileName, skipIndex);
        const legacyDeps = collect(legacyEntry.fileName, skipIndex);
        const nextSet = new Set(nextDeps.js);
        const settings: Record<string, string[]> = {};
        for (const [slug, suffix] of Object.entries(SETTINGS_SECTIONS)) {
          const chunk = findChunk(suffix);
          if (!chunk) continue;
          const deps = collect(chunk.fileName, skipIndex).js.filter((f) => !nextSet.has(f));
          if (deps.length > 0) settings[slug] = deps;
        }
        let font = "";
        for (const item of Object.values(bundle)) {
          if (item.type === "asset" && /^assets\/geist-latin-wght-normal-.*\.woff2$/.test(item.fileName)) {
            font = item.fileName;
            break;
          }
        }

        const manifest = JSON.stringify({ next: nextDeps, legacy: legacyDeps, settings, font });
        const script = `(function(){try{`
          + `var M=${manifest},l=location,p=l.pathname,h=l.hash?new URLSearchParams(l.hash.slice(1)):null,t=h?h.get("token"):null;`
          + `if(t&&p==="/signed-in")p="/";`
          + `if(p==="/settings"&&((l.search&&new URLSearchParams(l.search).has("tab"))||l.hash))p="/studio/settings";`
          + `var n=p.replace(/\\/+$/,"")||"/",x=n==="/"||n==="/needs"||n==="/promises"||n==="/settings"||n.indexOf("/settings/")===0||n.indexOf("/bot/")===0;`
          + `var d=document.head,b=x?M.next:M.legacy;`
          + `function a(r,u,s,y){var e=document.createElement("link");e.rel=r;if(s)e.as=s;if(y)e.type=y;e.crossOrigin="";e.href="/"+u;d.appendChild(e);}`
          + `for(var i=0;i<b.js.length;i++)a("modulepreload",b.js[i]);`
          + `for(var j=0;j<b.css.length;j++)a("preload",b.css[j],"style");`
          + `if(x&&n.indexOf("/settings")===0){var k=n==="/settings"?"engines":n.slice(10).toLowerCase(),g=M.settings[k];if(g)for(var m=0;m<g.length;m++)a("modulepreload",g[m]);}`
          + `if(x&&M.font)a("preload",M.font,"font","font/woff2");`
          + `var tok=t||localStorage.getItem("taskmaster.token");`
          + `if(x&&tok&&typeof window.fetch==="function"){`
          + `var srv=localStorage.getItem("taskmaster.server")||"",auth="Bearer "+tok,of=window.fetch.bind(window),c=Object.create(null),rem=0,at=Date.now(),chain=0;`
          + `var isRoom=n==="/"||n.indexOf("/bot/")===0;`
          + `var roomBot=n.indexOf("/bot/")===0?decodeURIComponent(n.slice(5)):(l.search?new URLSearchParams(l.search).get("bot"):null);`
          + `if(roomBot)roomBot=roomBot.trim()||null;`
          + `var rest=function(){if(window.fetch===wf)window.fetch=of;};`
          + `var maybeRest=function(){if(rem<=0&&chain<=0){clearTimeout(tm);rest();}};`
          + `var tm=setTimeout(function(){c=Object.create(null);rem=0;chain=0;rest();},10000);`
          + `function pre(path){var u=srv+path;if(c[u])return c[u].promise;var pr=of(u,{method:"GET",headers:{authorization:auth}});pr.then(function(){},function(){});c[u]={auth:auth,promise:pr};rem++;return pr;}`
          + `var pBots=pre("/api/bots"),pSess=pre("/api/computer/sessions");`
          + `pre("/api/inbox/bots?offset=0");pre("/api/computer/routines");pre("/api/computer/status");`
          + `if(isRoom){chain++;Promise.all([pBots,pSess]).then(function(rs){if(!rs[0].ok||!rs[1].ok)return;return Promise.all([rs[0].clone().json(),rs[1].clone().json()]).then(function(js){`
          + `if(Date.now()-at>=10000||window.fetch!==wf)return;`
          + `var def=(js[0]&&js[0].default_bot_id)||"taskmaster-pa",bid=roomBot||def,list=(js[1]&&js[1].sessions)||[],mine=[];`
          + `for(var z=0;z<list.length;z++){var s=list[z],sb=(s&&s.bot_id&&String(s.bot_id).trim())||"taskmaster-pa";if(sb===bid)mine.push(s);}`
          + `mine.sort(function(u,v){return(u.created_at-v.created_at)||String(u.id).localeCompare(String(v.id));});`
          + `var tail=mine.slice(-16);for(var w=0;w<tail.length;w++)pre("/api/computer/sessions/"+encodeURIComponent(tail[w].id));`
          + `});}).catch(function(){}).finally(function(){chain--;maybeRest();});}`
          + `var wf=function(inp,init){if(typeof inp==="string"&&Date.now()-at<10000){var en=c[inp],me=init&&init.method?String(init.method).toUpperCase():"GET",hd=init&&init.headers,ra=hd&&(typeof hd.get==="function"?hd.get("authorization"):(hd.authorization||hd.Authorization));`
          + `if(en&&me==="GET"&&ra===en.auth&&!(init&&init.signal&&init.signal.aborted)){delete c[inp];rem--;maybeRest();return en.promise;}}return of(inp,init);};`
          + `window.fetch=wf;}`
          + `}catch(e){}})();`;

        const tag = `<script>${script}</script>`;
        const marker = '<script type="module"';
        const idx = html.indexOf(marker);
        return idx >= 0 ? `${html.slice(0, idx)}${tag}\n    ${html.slice(idx)}` : html.replace("</head>", `    ${tag}\n  </head>`);
      },
    },
  };
}

// `npm run dev` talks to a daemon on this machine: `tm-daemon serve <project>`.
const daemon = process.env.TASKMASTER_DAEMON ?? "http://127.0.0.1:8737";

export default defineConfig({
  plugins: [isolateNextShell(), react(), routePreload(), precompress()],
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
