import { api, server, token } from "./api";

function notify(title: string, detail: string, ms: number) {
  void import("./overlay").then(({ toast }) => toast(title, detail, ms));
}

export function mobileDownloads() {
  return matchMedia("(max-width: 800px), (pointer: coarse)").matches ||
    /Android|iPhone|iPad|iPod/i.test(navigator.userAgent);
}

// Only fetch on an explicit tap. Never send the bearer to a URL supplied by a bot.
export async function downloadPath(raw: string) {
  let path = raw.trim().replace(/^file:\/\//i, "").replace(/(?:#L?\d+(?:-L?\d+)?|:\d+(?::\d+)?)$/, "");
  try { path = decodeURIComponent(path); } catch { /* literal percent in a filename */ }
  const filename = path.split(/[\\/]/).pop() || "download";
  const doc = path.match(/\/.taskmaster\/computer-docs\/([\w-]+)\/[^/]+$/);
  const endpoint = doc ? `/api/computer/docs/${doc[1]}/download` : `/api/file/raw?path=${encodeURIComponent(path)}`;
  try {
    const bearer = token();
    const response = await fetch(server() + endpoint, {
      headers: bearer ? { authorization: "Bearer " + bearer } : {},
      redirect: "error",
    });
    if (!response.ok) {
      throw new Error(response.status === 413 ? "This file exceeds the 16 MiB download limit."
        : response.status === 403 ? "Access to this file is restricted."
        : response.status === 401 ? "Sign in again to download files."
        : "Check that the file exists and is accessible on this machine.");
    }
    const url = URL.createObjectURL(await response.blob());
    const link = document.createElement("a");
    link.href = url;
    link.download = filename;
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  } catch (err) {
    notify("Could not download file", err instanceof Error ? err.message : String(err), 4500);
  }
}

export function openLinkedFile(path: string) {
  if (mobileDownloads()) return void downloadPath(path);
  void api.openComputerFile(path).catch(err =>
    notify("Could not open path", err instanceof Error ? err.message : String(err), 3500));
}
