/**
 * Tells who is speaking by the words. While a bot talks, the microphone hears it too. What it hears
 * and the bot did not say comes from a person.
 */
const bare = (text: string) => text.toLowerCase().replace(/[’']/g, "").replace(/[^\p{L}\p{N}]+/gu, " ").trim().split(" ").filter(Boolean);

/** The same word, give or take one letter. Numbers are written in many ways, so any two agree. */
function same(a: string, b: string): boolean {
  if (a === b) return true;
  const digits = /^\d+$/;
  if (digits.test(a) || digits.test(b)) return true;
  if (Math.min(a.length, b.length) < 4 || Math.abs(a.length - b.length) > 1) return false;
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  const [x, y] = [a.slice(i), b.slice(i)];
  return x.slice(1) === y.slice(1) || x === y.slice(1) || x.slice(1) === y;
}

/** For each word heard, whether it belongs to one stretch of what was said. At most about 40 × 80 words. */
function matched(heard: string[], said: string[]): boolean[] {
  const none = heard.map(() => false);
  if (!heard.length || !said.length) return none;
  let best = none;
  let most = 0;
  const reach = heard.length + 3;
  const step = Math.max(1, Math.floor(heard.length / 3));
  for (let from = 0; from === 0 || from < said.length - 1; from += step) {
    const part = said.slice(from, from + reach);
    const len = Array.from({ length: heard.length + 1 }, () => new Uint8Array(part.length + 1));
    for (let i = heard.length - 1; i >= 0; i--)
      for (let j = part.length - 1; j >= 0; j--)
        len[i]![j] = same(heard[i]!, part[j]!) ? len[i + 1]![j + 1]! + 1 : Math.max(len[i + 1]![j]!, len[i]![j + 1]!);
    if (len[0]![0]! <= most) continue;
    most = len[0]![0]!;
    best = [...none];
    for (let i = 0, j = 0; i < heard.length && j < part.length; ) {
      if (same(heard[i]!, part[j]!)) best[i++] = !!++j;
      else if (len[i + 1]![j]! >= len[i]![j + 1]!) i++;
      else j++;
    }
  }
  return best;
}

const CUT_IN = /^(stop|wait|hey|hold|no|sorry|okay|ok|excuse|quiet|pause|actually)$/;

/** 0: only the bot, or nothing. 1: perhaps a person. 2: surely a person. `said` is what the bot is saying now. */
export function personIn(text: string, said: string): 0 | 1 | 2 {
  const heard = bare(text);
  if (!heard.length) return 0;
  const own = matched(heard, bare(said));
  const count = own.filter(Boolean).length;
  if (count === 0) return heard.length >= 2 || CUT_IN.test(heard[0]!) ? 2 : 1;
  // The first and the last word may be cut in half, so they prove nothing.
  let run = 0;
  let longest = 0;
  own.forEach((ours, i) => {
    run = ours || i === 0 || (i === own.length - 1 && run === 0) ? 0 : run + 1;
    longest = Math.max(longest, run);
  });
  const order = heard.find((w, i) => !own[i] && /^(stop|wait|hey)$/.test(w));
  if (longest >= 3 || (heard.length >= 4 && count < heard.length / 2) || (order && !bare(said).includes(order))) return 2;
  return longest === 2 || order ? 1 : 0;
}

/** Takes the bot's own words off the front of what the microphone caught when someone cut in. */
export function withoutOwnWords(text: string, said: string): string {
  const words = text.trim().split(/\s+/).filter((w) => bare(w).length);
  const heard = words.map((w) => bare(w).join(""));
  const own = matched(heard, bare(said));
  let end = 0;
  let ours = 0;
  own.forEach((yes, i) => {
    if (!yes) return;
    ours++;
    // A stretch counts while most of it is the bot. One shared word at the front is a coincidence.
    if (ours >= 2 && ours / (i + 1) >= 0.7 && (own[i - 1] || i + 1 === own.length)) end = i + 1;
  });
  const rest = words.slice(end).join(" ").replace(/^[\s,.;:!?–—-]+/, "");
  return end ? rest.charAt(0).toUpperCase() + rest.slice(1) : text.trim();
}
