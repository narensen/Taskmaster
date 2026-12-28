/** What Google Play asks of an app: nothing it does not use, and drawn to the edges as Android 16 wants it. */
const forPlay = config => ({
  ...config,
  plugins: [...config.plugins, "./scripts/withPlay"],
  android: {
    ...config.android,
    edgeToEdgeEnabled: true,
    blockedPermissions: [
      "android.permission.SYSTEM_ALERT_WINDOW",
      "android.permission.READ_EXTERNAL_STORAGE",
      "android.permission.WRITE_EXTERNAL_STORAGE",
      "android.permission.REQUEST_INSTALL_PACKAGES",
    ],
  },
});

module.exports = ({ config: base }) => {
  const config = process.env.EXPO_PUBLIC_PLAY === "1" ? forPlay(base) : base;
  const projectId = process.env.EXPO_PROJECT_ID || config.extra?.eas?.projectId;
  if (!projectId) {
    if (process.env.EAS_BUILD) throw new Error("Set EXPO_PROJECT_ID before building.");
    return config;
  }
  return {
    ...config,
    extra: { ...config.extra, eas: { projectId } },
    android: {
      ...config.android,
      ...(process.env.GOOGLE_SERVICES_JSON && { googleServicesFile: process.env.GOOGLE_SERVICES_JSON }),
    },
    runtimeVersion: { policy: "appVersion" },
    updates: { url: "https://u.expo.dev/" + projectId, checkAutomatically: "ON_LOAD" },
  };
};
