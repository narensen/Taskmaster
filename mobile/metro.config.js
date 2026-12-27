const { getDefaultConfig } = require("expo/metro-config");
const { execFileSync } = require("node:child_process");
const path = require("node:path");
// scripts/android.sh builds the page itself, before it copies this folder away from the web app.
if (!process.env.TM_PHONE_PAGE_BUILT) execFileSync(process.execPath, [path.resolve(__dirname, "../web/cloud/embed.mjs")], { stdio: ["ignore", "ignore", "inherit"] });
module.exports = getDefaultConfig(__dirname);
