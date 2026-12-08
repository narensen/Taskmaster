import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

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
  plugins: [react()],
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
