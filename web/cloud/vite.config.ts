import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { copyFileSync } from "node:fs";
import { resolve } from "node:path";
export default defineConfig({
  publicDir: resolve(__dirname, "../public"),
  plugins: [
    react(),
    {
      name: "cloud-headers",
      closeBundle() {
        copyFileSync(resolve(__dirname, "vercel.json"), resolve(__dirname, "dist/vercel.json"));
      },
    },
  ],
});
