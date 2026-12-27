import { server } from "../../api";
import { isDesktop } from "../../desktop";

/** Whether the daemon runs on the computer in front of the person. From a phone, only the phone's own files make sense. */
export function filesAreHere(): boolean {
  const base = server() || window.location.origin;
  const near = /^(https?:\/\/)?(localhost|127\.\d+\.\d+\.\d+|\[::1\])(:|\/|$)/i.test(base);
  return near || (isDesktop() && !server());
}
