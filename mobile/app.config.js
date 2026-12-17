module.exports = ({ config }) => {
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
