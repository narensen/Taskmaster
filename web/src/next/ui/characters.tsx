import type { ReactNode } from "react";
import type { BotShape } from "../store/types";

/**
 * One character per shape, on a 48 unit grid. Moving parts (`backTop`, `backSide`,
 * `frontTop`, `frontSide`) are split so BotMark can render each in its own composited
 * HTML layer instead of animating nodes inside one SVG.
 */
export interface Character {
  name: string;
  /** Moving top part sitting behind the body (rays, sprout, antennae, spikes, spout). */
  backTop?: ReactNode;
  /** Moving side part sitting behind the body (lightning, legs, back ring, tail, tentacles, arms). */
  backSide?: ReactNode;
  /** Static parts behind the body. */
  back?: ReactNode;
  body: ReactNode;
  /** Static parts over the body. */
  front?: ReactNode;
  /** Moving side part sitting over the body (planet front ring). */
  frontSide?: ReactNode;
  /** Moving top part sitting over the body (sparkles, inner ears, mushroom cap, flower). */
  frontTop?: ReactNode;
  /** Transform origin in 48-unit percent coords matching each part's fill-box pivot. */
  topOrigin?: string;
  sideOrigin?: string;
  /** Middle of the eyes, half the gap between them, and their size. */
  eyes: { x?: number; y: number; gap: number; scale: number };
  /** Where the mouth goes when the usual place is off the face. */
  mouth?: { y: number; scale: number };
  /** Eyes sit on the pale part of the character, not on its colour. */
  pale?: boolean;
}

const shade = { fill: "var(--mark-shade)" };
const light = { fill: "var(--mark-light)" };
const line = { fill: "none", stroke: "var(--mark-shade)", strokeLinecap: "round" as const, strokeLinejoin: "round" as const };

export const CHARACTERS: Record<BotShape, Character> = {
  chad: {
    name: "Taskmaster",
    body: <path d="M10.6 5.8h26.8q6.7 0 6.7 6.7v6.7q0 6.7-6.7 6.7H29.3v2.4q2.9.7 2.9 4.8v3.8q0 5.3-5.3 5.3H21.1q-5.3 0-5.3-5.3V33.1q0-4.1 2.9-4.8v-2.4H10.6q-6.7 0-6.7-6.7v-6.7q0-6.7 6.7-6.7Z" />,
    front: <rect x="10.1" y="9.1" width="27.8" height="13.4" rx="3.8" fill="#14131A" />,
    eyes: { y: 15.8, gap: 4.8, scale: 1.5 },
    mouth: { y: 19.9, scale: 0.8 },
  },
  lumi: {
    name: "Lantern",
    backTop: (
      <g fill="none" stroke="var(--mark-light)" strokeWidth="2.6" strokeLinecap="round">
        <path d="M24 1.8v2.4M7.4 7.6l1.8 1.8M40.6 7.6l-1.8 1.8" />
      </g>
    ),
    topOrigin: "50% 19.6%",
    body: <path d="M24 7.2c9 0 15.6 6.4 15.6 14.4 0 5.7-3.1 9-5.4 11.7-1.2 1.4-1.9 2.5-1.9 4.2H15.7c0-1.7-.7-2.8-1.9-4.2-2.3-2.7-5.4-6-5.4-11.7 0-8 6.6-14.4 15.6-14.4Z" />,
    front: (
      <>
        <rect x="16.2" y="38.7" width="15.6" height="3.2" rx="1.6" style={shade} />
        <rect x="19.2" y="43" width="9.6" height="3" rx="1.5" style={shade} />
        <path d="M14.2 17.8c.8-2.8 2.7-4.8 5.3-5.8" fill="none" stroke="var(--mark-light)" strokeWidth="2.2" strokeLinecap="round" />
      </>
    ),
    eyes: { y: 23.5, gap: 5, scale: 1.65 },
  },
  pip: {
    name: "Sprout",
    backTop: (
      <g>
        <path d="M24 19V10" style={line} strokeWidth="2.6" />
        <path d="M24 12.4C18.6 12.9 13.6 9.7 13 2.8c6.6-.6 11 3 11 9.6Z" style={light} />
        <path d="M24 14c4.6.5 9.2-2 10-8C28.3 5.2 24 8.2 24 14Z" style={shade} />
      </g>
    ),
    topOrigin: "49% 39.6%",
    body: <path d="M24 16.5c9.2 0 16 6 16 14.2C40 39.2 33.4 45 24 45S8 39.2 8 30.7c0-8.2 6.8-14.2 16-14.2Z" />,
    eyes: { y: 30, gap: 5, scale: 1.65 },
  },
  nova: {
    name: "Star",
    body: <path d="M24 6.5l5.3 11.2 12.2 1.7-8.9 8.6 2.2 12.2L24 34.4 13.2 40.2l2.2-12.2-8.9-8.6 12.2-1.7Z" stroke="var(--mark-body)" strokeWidth="6.4" strokeLinejoin="round" />,
    frontTop: (
      <g style={light}>
        <path d="M41.5 3.2c.4 2.3 1.3 3.2 3.6 3.6-2.3.4-3.2 1.3-3.6 3.6-.4-2.3-1.3-3.2-3.6-3.6 2.3-.4 3.2-1.3 3.6-3.6Z" />
        <circle cx="6.2" cy="8.2" r="1.5" />
      </g>
    ),
    topOrigin: "51.9% 21.7%",
    eyes: { y: 25.5, gap: 4.7, scale: 1.55 },
  },
  bolt: {
    name: "Storm",
    backSide: <path d="M26.4 28 16.8 39.4h6.3L20.4 47l11.8-11.6h-6.4L29.6 28Z" style={light} />,
    sideOrigin: "51% 58.3%",
    body: <path d="M13.6 34C7.6 34 3 29.7 3 24.3c0-5 3.7-8.9 8.6-9.6C13.5 8.8 18.6 5 24.7 5c7 0 12.5 4.8 13.6 11.4 4 .9 6.7 4.2 6.7 8.4 0 5.2-4.2 9.2-9.7 9.2Z" />,
    eyes: { y: 22.5, gap: 5.2, scale: 1.65 },
  },
  hex: {
    name: "Beetle",
    backSide: (
      <g style={line} strokeWidth="2.8">
        <path d="M11 27.5 5 25M10.5 33.5H4M12 39l-5 3.8M37 27.5l6-2.5M37.5 33.5H44M36 39l5 3.8" />
      </g>
    ),
    backTop: (
      <g style={line} strokeWidth="2.4">
        <path d="M18.5 8.5C17.8 5.5 16 3.6 13 3M29.5 8.5c.7-3 2.5-4.9 5.5-5.5" />
      </g>
    ),
    topOrigin: "50% 17.7%",
    sideOrigin: "50% 52.1%",
    back: <path d="M24 5.5c7 0 12 4.6 12 11.5v6H12v-6c0-6.9 5-11.5 12-11.5Z" style={shade} />,
    body: <path d="M24 21c8.6 0 14.5 4.7 14.5 12S32.6 46 24 46 9.5 40.3 9.5 33 15.4 21 24 21Z" />,
    front: (
      <>
        <path d="M24 22v23.5" style={line} strokeWidth="2" />
        <circle cx="16.8" cy="31" r="2.3" style={shade} /><circle cx="31.2" cy="31" r="2.3" style={shade} />
        <circle cx="18.4" cy="38.6" r="1.7" style={shade} /><circle cx="29.6" cy="38.6" r="1.7" style={shade} />
        <ellipse cx="18.8" cy="14.8" rx="3.9" ry="4.3" fill="#FBFAF6" /><ellipse cx="29.2" cy="14.8" rx="3.9" ry="4.3" fill="#FBFAF6" />
      </>
    ),
    eyes: { y: 15, gap: 5.2, scale: 1.15 },
    pale: true,
  },
  rex: {
    name: "Dino",
    backTop: (
      <g style={shade}>
        <path d="M13 15.5 11.4 6.4 20 10ZM19.6 10.4 24 2l4.4 8.4ZM28 10l8.6-3.6L35 15.5Z" stroke="var(--mark-shade)" strokeWidth="1.6" strokeLinejoin="round" />
      </g>
    ),
    topOrigin: "50% 32.3%",
    body: <path d="M24 9.5c8.8 0 14.5 6 14.5 14.5v4.5c4.2-.2 6.7-2.6 7.3-6.3.2 9-2.7 14.9-7.3 17.6v2.4a2.8 2.8 0 0 1-2.8 2.8h-4.4a2.8 2.8 0 0 1-2.8-2.8h-9a2.8 2.8 0 0 1-2.8 2.8h-4.4a2.8 2.8 0 0 1-2.8-2.8V24c0-8.5 5.7-14.5 14.5-14.5Z" />,
    front: (
      <>
        <path d="M16.5 32.5c0-3 3.4-4.7 7.5-4.7s7.5 1.7 7.5 4.7v6.7h-15Z" style={light} />
        <path d="M18.7 33.2h10.6M18.7 36.6h10.6" style={line} strokeWidth="1.5" opacity="0.55" />
      </>
    ),
    eyes: { y: 20.5, gap: 5.4, scale: 1.55 },
  },
  orb: {
    name: "Planet",
    backSide: <path d="M9.2 30.8C3.2 36 1.2 40.2 3 42c3.4 3.3 16.2-2.5 27.3-13.2S46.8 7.2 43.4 3.9c-1.8-1.7-6 .3-11.2 5.3" fill="none" stroke="var(--mark-light)" strokeWidth="3.4" strokeLinecap="round" />,
    sideOrigin: "49% 6.9%",
    body: <circle cx="23.5" cy="23.5" r="15" />,
    front: <circle cx="16" cy="13.8" r="2.3" style={shade} opacity="0.7" />,
    frontSide: <path d="M8.2 32.2c-4.5 4.4-6.6 8.4-5.2 9.8 3.4 3.3 16.2-2.5 27.3-13.2S46.8 7.2 43.4 3.9c-1.3-1.2-4-.3-7.5 2" fill="none" stroke="var(--mark-light)" strokeWidth="3.4" strokeLinecap="round" />,
    eyes: { x: 21, y: 21, gap: 4.4, scale: 1.45 },
  },
  milo: {
    name: "Cat",
    backSide: <path d="M36 40c5.5.8 8.6-1.8 8.4-5.8-.1-2.4-1.9-3.7-1.7-6" style={line} strokeWidth="4" />,
    sideOrigin: "83.8% 58.8%",
    body: <path d="M8.2 7.6c0-2.5 2.7-3.5 4.5-1.9l5.6 5.2c1.8-.5 3.7-.7 5.7-.7s3.9.2 5.7.7l5.6-5.2c1.8-1.6 4.5-.6 4.5 1.9V27.5C39.8 37.8 33.2 45 24 45S8.2 37.8 8.2 27.5Z" />,
    front: (
      <>
        <path d="M22.3 30.5h3.4L24 32.6Z" style={shade} stroke="var(--mark-shade)" strokeWidth="1.2" strokeLinejoin="round" />
        <path d="M13 31.5l-7-1.2M13 34.7 6.6 36.8M35 31.5l7-1.2M35 34.7l6.4 2.1" style={line} strokeWidth="1.5" />
      </>
    ),
    frontTop: (
      <g style={shade}>
        <path d="M11.3 10.3c0-.7.7-1 1.2-.6l3.3 3c-2 .9-3.5 2-4.5 3.4ZM36.7 10.3c0-.7-.7-1-1.2-.6l-3.3 3c2 .9 3.5 2 4.5 3.4Z" />
      </g>
    ),
    topOrigin: "50% 33.5%",
    eyes: { y: 25, gap: 6, scale: 1.65 },
  },
  ink: {
    name: "Octopus",
    backSide: (
      <>
        <g>
          <rect x="6.8" y="24" width="7.4" height="18" rx="3.7" /><rect x="16" y="26" width="7.4" height="20.5" rx="3.7" />
          <rect x="24.6" y="26" width="7.4" height="20.5" rx="3.7" /><rect x="33.8" y="24" width="7.4" height="18" rx="3.7" />
        </g>
        <g style={light}>
          <circle cx="10.5" cy="38.3" r="1.3" /><circle cx="19.7" cy="42.4" r="1.3" />
          <circle cx="28.3" cy="42.4" r="1.3" /><circle cx="37.5" cy="38.3" r="1.3" />
        </g>
      </>
    ),
    sideOrigin: "50% 50%",
    body: <path d="M24 3.5c10.3 0 17.2 7 17.2 16.5 0 5.6-1.7 9-4.4 12.5H11.2C8.5 29 6.8 25.6 6.8 20 6.8 10.5 13.7 3.5 24 3.5Z" />,
    front: (
      <g style={light}>
        <ellipse cx="15.5" cy="10.8" rx="2.8" ry="1.7" transform="rotate(-38 15.5 10.8)" />
      </g>
    ),
    eyes: { y: 21.5, gap: 5.8, scale: 1.75 },
  },
  cap: {
    name: "Mushroom",
    body: <path d="M13.8 24h20.4c0 4.6 1.8 8.4 1.8 13.2 0 5-3.6 8.3-8 8.3h-8c-4.4 0-8-3.3-8-8.3 0-4.8 1.8-8.6 1.8-13.2Z" style={light} />,
    frontTop: (
      <>
        <path d="M24 3.5c11.8 0 20.3 7.7 20.3 18.3 0 3-1.8 4.9-4.7 4.9H8.4c-2.9 0-4.7-1.9-4.7-4.9C3.7 11.2 12.2 3.5 24 3.5Z" />
        <g style={light}>
          <circle cx="24" cy="11.5" r="3.9" /><circle cx="12.2" cy="19" r="3" /><circle cx="35.8" cy="19" r="3" />
        </g>
      </>
    ),
    topOrigin: "50% 55.6%",
    eyes: { y: 34.5, gap: 4.7, scale: 1.5 },
    pale: true,
  },
  fin: {
    name: "Whale",
    backTop: (
      <g style={{ ...line, stroke: "var(--mark-light)" }} strokeWidth="2.8">
        <path d="M20 12.5V8.6C20 5.6 17.8 3.8 14.8 4M20 8.6c0-3 2.2-4.8 5.2-4.6" />
      </g>
    ),
    backSide: <path d="M34 31c4-2.7 5.6-6.4 5.2-11-3.4-.4-5.7-2.3-6.2-5.5 3.6-.5 6.2.6 7.8 3.2 1.3-2.8 3.5-4.2 6.7-4-.1 3.3-1.6 5.5-4.5 6.7.6 8-1.7 14.2-7.5 17.6Z" style={shade} />,
    topOrigin: "41.7% 26%",
    sideOrigin: "83.8% 28.5%",
    body: <path d="M20.5 14.5c10.8 0 18 6.4 18 15.3 0 9-7.5 15.2-18 15.2S2.5 38.8 2.5 29.8c0-8.9 7.2-15.3 18-15.3Z" />,
    front: <path d="M4.5 36.5c3.4 5.3 9.3 8.5 16 8.5s12.6-3.2 16-8.5c-4.7 1.7-10.2 2.5-16 2.5s-11.3-.8-16-2.5Z" style={light} />,
    eyes: { x: 20.5, y: 27.5, gap: 7, scale: 1.5 },
  },
  dune: {
    name: "Cactus",
    backSide: (
      <g fill="none" stroke="var(--mark-body)" strokeWidth="6.6" strokeLinecap="round" strokeLinejoin="round">
        <path d="M17 27.5h-4.5c-2.5 0-4-1.5-4-4V18M31 24h4.5c2.5 0 4-1.5 4-4v-5.5" />
      </g>
    ),
    sideOrigin: "50% 30.2%",
    body: <path d="M24 6c6.3 0 10.3 4.3 10.3 10.5V38H13.7V16.5C13.7 10.3 17.7 6 24 6Z" />,
    front: <path d="M11 34.5h26c1 0 1.7.9 1.4 1.9l-2.1 7.6c-.3 1.2-1.4 2-2.6 2H14.3c-1.2 0-2.3-.8-2.6-2l-2.1-7.6c-.3-1 .4-1.9 1.4-1.9Z" style={shade} />,
    frontTop: (
      <>
        <g style={light}><circle cx="24" cy="2.9" r="2.1" /><circle cx="20.6" cy="5.4" r="2.1" /><circle cx="27.4" cy="5.4" r="2.1" /></g>
        <circle cx="24" cy="5.2" r="1.5" style={shade} />
      </>
    ),
    topOrigin: "50% 15.6%",
    eyes: { y: 20.5, gap: 4.5, scale: 1.5 },
  },
};
