import { existsSync, readFileSync, rmSync } from "node:fs";
import { STATE } from "./setup";

function sleep(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms));
}

function isPidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ESRCH") return false;
    return true;
  }
  if (process.platform === "linux") {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const close = stat.lastIndexOf(")");
      if (close >= 0 && stat.slice(close + 2, close + 3) === "Z") return false;
    } catch {
      return false;
    }
  }
  return true;
}

function isGroupAlive(pid: number): boolean {
  if (process.platform === "win32") return isPidAlive(pid);
  if (isPidAlive(pid)) return true;
  try {
    process.kill(-pid, 0);
    return true;
  } catch (err) {
    return (err as NodeJS.ErrnoException).code !== "ESRCH";
  }
}

function signalProcessTree(pid: number, signal: NodeJS.Signals) {
  if (process.platform !== "win32") {
    try {
      process.kill(-pid, signal);
      return;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== "ESRCH") throw err;
    }
  }
  try {
    process.kill(pid, signal);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== "ESRCH") throw err;
  }
}

async function stopAndWait(pid: number) {
  if (!isGroupAlive(pid)) return;
  signalProcessTree(pid, "SIGTERM");
  const termDeadline = Date.now() + 5_000;
  while (Date.now() < termDeadline) {
    if (!isGroupAlive(pid)) return;
    await sleep(25);
  }
  if (!isGroupAlive(pid)) return;
  signalProcessTree(pid, "SIGKILL");
  const killDeadline = Date.now() + 2_000;
  while (Date.now() < killDeadline) {
    if (!isGroupAlive(pid)) return;
    await sleep(25);
  }
}

export default async function teardown() {
  if (!existsSync(STATE)) return;
  const state = JSON.parse(readFileSync(STATE, "utf8")) as {
    pid: number;
    base: string;
    fixture: { pid: number } | null;
  };
  const pids = [state.pid, state.fixture?.pid].filter((pid): pid is number => typeof pid === "number" && pid > 0);
  await Promise.all(pids.map((pid) => stopAndWait(pid)));
  rmSync(state.base, { recursive: true, force: true });
  rmSync(STATE, { force: true });
}
