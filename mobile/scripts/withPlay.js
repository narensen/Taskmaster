const { withAndroidManifest } = require("expo/config-plugins");

// Android 16 no longer tells React Native 0.79 about the back button unless the app says it answers the old way.
module.exports = config => withAndroidManifest(config, mod => {
  const app = mod.modResults.manifest.application[0];
  app.$["android:enableOnBackInvokedCallback"] = "false";
  return mod;
});
