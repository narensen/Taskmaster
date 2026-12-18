import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { copyFileSync } from "node:fs";
import { resolve } from "node:path";
export default defineConfig({
  publicDir: resolve(import.meta.dirname, "../public"),
  plugins: [
    react(),
    {
      name: "cloud-headers",
      closeBundle() {
        if (process.env.TM_EMBED) return;
        copyFileSync(resolve(import.meta.dirname, "vercel.json"), resolve(import.meta.dirname, "dist/vercel.json"));
      },
    },
  ],
});
