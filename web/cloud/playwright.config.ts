import { defineConfig } from "@playwright/test";
export default defineConfig({
  use: { launchOptions: { executablePath: process.env.TASKMASTER_CHROME || "/usr/bin/google-chrome" } },
  reporter: "list",
  timeout: 20000,
});
