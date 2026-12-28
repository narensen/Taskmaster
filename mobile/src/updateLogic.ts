/** What a computer has for this app. `made` is when a page was built, `needs` the oldest shell that can show it. */
export interface PageOffer { made: number; needs: number; sign: string; size: number }
export interface AppOffer { code: number; version: string; size: number }
export interface Page { made: number; needs: number; html: string }
/** How often a page was started, and the last one that came up. */
export interface Trial { made: number; tries: number; good?: number }

const TRIES = 2;

/** A page fetched earlier, if it is whole, newer than the one inside the app, and made for this shell. */
export function savedPage(raw: string | null, inside: Pick<Page, "made">, level: number): Page | null {
  if (!raw) return null;
  try {
    const page = JSON.parse(raw) as Partial<Page>;
    if (typeof page.html !== "string" || !page.html.includes("__TM_HOST__")) return null;
    if (typeof page.made !== "number" || typeof page.needs !== "number") return null;
    return page.made > inside.made && page.needs <= level ? (page as Page) : null;
  } catch {
    return null;
  }
}

/** Counts a start of a page that has not proved itself. "bad" once it was started twice and never came up. */
export function startPage(trial: Trial | null, made: number): Trial | "bad" {
  if (trial?.good === made) return trial;
  const tries = trial?.made === made ? trial.tries : 0;
  return tries >= TRIES ? "bad" : { made, tries: tries + 1, good: trial?.good };
}

export function wantsPage(offer: PageOffer | undefined, have: number, level: number, trial: Trial | null): offer is PageOffer {
  if (!offer || typeof offer.sign !== "string" || !(offer.made > have) || !(offer.needs <= level)) return false;
  return !(trial?.made === offer.made && trial.tries >= TRIES && trial.good !== offer.made);
}

/** `refused` is a file whose signature did not fit: 50 MB that would only be refused again. */
export function wantsApp(offer: AppOffer | undefined, code: number, refused = ""): offer is AppOffer {
  return !!offer && Number.isSafeInteger(offer.code) && offer.code > code && offer.size > 0 && appFile(offer) !== refused;
}

export function appFile(offer: AppOffer): string {
  return `${offer.code}/${offer.size}`;
}

/** What the page shows under "App version". */
export interface UpdateState {
  version: string;
  phase: "idle" | "checking" | "latest" | "fetching" | "ready" | "installing" | "failed";
  next?: string;
  got?: number;
  size?: number;
  problem?: string;
}
