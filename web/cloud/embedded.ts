import type { TaskmasterClient } from "../../mobile/src/transport/client";
import type { BotMessageRow, ComputerScreenSnapshot } from "../../mobile/src/types";

export interface Host {
  id: string;
  name: string;
  direct: boolean;
  cloud: boolean;
}
export interface OpenSessionRequest {
  bot: string;
  /** Left out for the bot's latest conversation. */
  session?: string;
  /** A coding thread instead of a chat. */
  code?: string;
  nonce?: number;
}
/** Words and files on their way to a bot. The files are on the computer already. */
export interface Gift { text: string; files: { id: string; name: string }[]; problem?: string }
declare global {
  interface Window {
    ReactNativeWebView?: { postMessage(message: string): void };
    tmHost?: {
      nativeVoice?: boolean;
      /** The app can forget computers when the page asks. */
      forgets?: boolean;
      /** The app shows the bots' faces in notifications and calls. */
      faces?: boolean;
      /** The app fetches its own new versions, and can be asked how that goes. */
      updates?: boolean;
      /** The app takes reports about replies. */
      reports?: boolean;
      /** The app came from Google Play, which has no calendar in it. */
      play?: boolean;
      /** The app can carry Code. */
      code?: boolean;
      active: string;
      hosts: Host[];
      /** Optional conversation to open at boot, exact session id preserved. */
      open?: OpenSessionRequest;
    };
    /** Closes what is open on top. Called for Android's back button. */
    tmBack?: () => void;
    /** Something another app on the phone shared. */
    tmShare?: (gift: Gift) => void;
    /** What the phone wanted from the page before it could listen. */
    tmLeft?: { open?: OpenSessionRequest; share?: Gift };
    tmOpenSession?: (request: OpenSessionRequest) => void;
    /** How much of a file has left the phone, from 0 to 1, by the number of its request. */
    tmPart?: (id: number, part: number) => void;
    tmReceive?: (message: {
      id: number;
      value?: unknown;
      error?: string;
    }) => void;
  }
}
export const host = window.tmHost;
// The page may not leave its own address, so the phone's browser opens what a reply links to.
// A link to a file on the computer has nothing to open here.
addEventListener("click", (e) => {
  const link = (e.target as Element | null)?.closest?.("a[href]");
  if (!link) return;
  const web = /^https?:\/\//i.test(link.getAttribute("href") ?? "");
  if (web && !host) return;
  e.preventDefault();
  e.stopPropagation();
  if (web) native("link", link.getAttribute("href"));
  const thread = /^\/code\/([\w-]+)$/.exec(link.getAttribute("href") ?? "")?.[1];
  if (thread && host?.code) window.tmOpenSession?.({ bot: "", code: thread });
}, true);
let serial = 0;
const pending = new Map<number, (value: unknown, error?: string) => void>();
window.tmReceive = ({ id, value, error }) => pending.get(id)?.(value, error);
export function native(action: string, ...args: unknown[]) {
  window.ReactNativeWebView?.postMessage(JSON.stringify({ action, args }));
}
const parts = new Map<number, (part: number) => void>();
window.tmPart = (id, part) => parts.get(id)?.(part);
export function rpc<T = unknown>(action: string, ...args: unknown[]) {
  return ask<T>(action, args);
}
/** `onPart` hears how far a file is. As long as it moves, it is not given up. */
function ask<T>(action: string, args: unknown[], onPart?: (part: number) => void) {
  const id = ++serial;
  return new Promise<T>((resolve, reject) => {
    let timer: ReturnType<typeof setTimeout>;
    const wait = () => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        pending.delete(id);
        parts.delete(id);
        reject(Error("Computer timed out."));
      }, 75000);
    };
    wait();
    if (onPart) parts.set(id, (part) => { wait(); onPart(part); });
    pending.set(id, (value, error) => {
      clearTimeout(timer);
      pending.delete(id);
      parts.delete(id);
      if (error) reject(Error(error));
      else resolve(value as T);
    });
    window.ReactNativeWebView?.postMessage(
      JSON.stringify({ action, args, id }),
    );
  });
}
export function embeddedClient() {
  return new Proxy({} as TaskmasterClient, {
    get(_, name) {
      if (name === "subscribeDesktop") {
        return (frame: (value: ComputerScreenSnapshot) => void, stop: () => void, session?: string) => {
          const id = ++serial;
          pending.set(id, value => {
            if (value) frame(value as ComputerScreenSnapshot);
            else {
              pending.delete(id);
              stop();
            }
          });
          native("watchDesktop", id, session);
          return { close() { pending.delete(id); native("stopDesktop", id); } };
        };
      }
      if (name === "sendFile") return (file: string, data: string, onPart?: (part: number) => void) => ask("sendFile", [file, data], onPart);
      if (name === "subscribeBotMessages")
        return (
          bot: string,
          handlers: { onMessage(row: BotMessageRow): void },
          working?: string,
        ) => {
          const id = ++serial;
          pending.set(id, (value) =>
            handlers.onMessage(value as BotMessageRow),
          );
          native("subscribe", bot, id, working);
          return {
            close() {
              pending.delete(id);
              native("unsubscribe", id);
            },
          };
        };
      return (...args: unknown[]) => rpc(String(name), ...args);
    },
  });
}
