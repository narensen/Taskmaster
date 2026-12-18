const { getDefaultConfig } = require("expo/metro-config");
const { execFileSync } = require("node:child_process");
const path = require("node:path");
execFileSync(process.execPath, [path.resolve(__dirname, "../web/cloud/embed.mjs")], { stdio: ["ignore", "ignore", "inherit"] });
module.exports = getDefaultConfig(__dirname);
