const { withFinalizedMod } = require("expo/config-plugins");
const fs = require("node:fs/promises");
const path = require("node:path");

// The picture is drawn to every edge with its middle kept for Android's own shape, so it needs no inset.
module.exports = config => withFinalizedMod(config, ["android", async mod => {
  const dir = path.join(mod.modRequest.platformProjectRoot, "app/src/main/res/mipmap-anydpi-v26");
  await fs.mkdir(dir, { recursive: true });
  const icon = `<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
  <background android:drawable="@color/iconBackground"/>
  <foreground android:drawable="@mipmap/ic_launcher_foreground"/>
</adaptive-icon>\n`;
  for (const name of ["ic_launcher", "ic_launcher_round"]) {
    await fs.writeFile(path.join(dir, name + ".xml"), icon);
  }
  return mod;
}]);
