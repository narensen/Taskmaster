import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { copyFileSync } from "node:fs";
import { resolve } from "node:path";
// In the Android app the phone itself talks, pairs and keeps the keys, so the page leaves those parts out.
const elsewhere = resolve(import.meta.dirname, "native.ts");
export default defineConfig({
  resolve: { alias: process.env.TM_EMBED ? ["TaskVoice", "Persona", "session"].map((name) => ({ find: "./" + name, replacement: elsewhere })) : [] },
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
