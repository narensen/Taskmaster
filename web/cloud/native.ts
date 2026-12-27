// Stands in for the parts of the page that the Android app does itself. Only `embed.mjs` uses it.
import type { MachineProfile } from "../../mobile/src/types";

export const TaskVoice = () => null;
export const PersonaCall = () => null;
export const profiles = (): MachineProfile[] => [];
export const restore = () => null;
export const parseLink = () => null;
export const select = () => {};
export const forget = () => {};
export const clientFor = (): never => {
  throw Error("The phone holds the connection.");
};
