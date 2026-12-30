export const AUTO_UPDATE_INITIAL_DELAY_MS = 15_000;
export const AUTO_UPDATE_INTERVAL_MS = 4 * 60 * 60 * 1000;
export const AUTO_UPDATE_STORAGE_KEY = "taskmaster.autoUpdate";
export const DISMISSED_VERSION_KEY = "taskmaster.updateDismissedVersion";

/** The reason behind a failure. The desktop app rejects with a plain string, the daemon with an Error. */
export function formatUpdateReason(err: unknown): string {
  const text = (err instanceof Error ? err.message : typeof err === "string" ? err : "").trim();
  return text ? ` ${text.charAt(0).toUpperCase()}${text.slice(1)}${/[.!?]$/.test(text) ? "" : "."}` : "";
}

export function formatInstallProgress(
  progress: { downloaded: number; total: number | null } | null,
  sizeFormatter: (n: number) => string,
  ready?: boolean,
): string {
  if (!progress?.downloaded) return ready ? "Installing update…" : "Starting the download…";
  const { downloaded, total } = progress;
  if (!total) return `Downloading: ${sizeFormatter(downloaded)} so far.`;
  if (downloaded >= total) return "Downloaded. Checking and installing…";
  return `Downloading: ${sizeFormatter(downloaded)} of ${sizeFormatter(total)} (${Math.floor((downloaded / total) * 100)}%).`;
}

export function parseAutoUpdatePref(raw: string | null | undefined): boolean {
  if (raw === "0" || raw === "false") return false;
  return true;
}

export function isValidWebUpdatePayload(
  val: unknown,
): val is { update_available: boolean; latest_version: string; current_version: string; asset_url: string | null } {
  if (!val || typeof val !== "object") return false;
  const obj = val as Record<string, unknown>;
  return (
    typeof obj.update_available === "boolean" &&
    typeof obj.latest_version === "string" &&
    obj.latest_version.length > 0
  );
}

export function shouldShowShellUpdateCard(args: {
  status: string;
  version: string | null;
  canInstall: boolean;
  dismissedVersion: string | null;
  doneDismissed: boolean;
  installSource?: "rail" | "settings" | null;
}): boolean {
  if (args.status === "installing") return true;
  if (args.status === "done" && !args.doneDismissed) return true;
  if (args.status === "install-failed" && args.installSource === "rail" && !args.doneDismissed) return true;
  if (args.status === "available" && args.canInstall && Boolean(args.version) && args.version !== args.dismissedVersion) {
    return true;
  }
  return false;
}

export function shouldShowSettingsUpdateDot(args: {
  status: string;
  version: string | null;
  canInstall: boolean;
  dismissedVersion: string | null;
}): boolean {
  return (
    args.status === "available" &&
    args.canInstall &&
    Boolean(args.version) &&
    args.version === args.dismissedVersion
  );
}
