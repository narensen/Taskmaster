import type { ReactNode } from "react";

/** Small coloured things, drawn like the bots' islands: a lit side, a shaded side, and a highlight. */
function Pic({ size = 28, children }: { size?: number; children: ReactNode }) {
  return <svg className="ph-pic" width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden>{children}</svg>;
}
type P = { size?: number };

export const InboxPic = ({ size }: P) => (
  <Pic size={size}>
    <path d="M8 5.5h16a2 2 0 0 1 2 1.7L27 15H5l1-7.8a2 2 0 0 1 2-1.7Z" fill="#fff" />
    <path d="M10 9h12M10 12h8" stroke="#ffb48a" strokeWidth="1.8" strokeLinecap="round" />
    <path d="M4 15.5A1.5 1.5 0 0 1 5.5 14H11a1 1 0 0 1 1 .9 4 4 0 0 0 8 0 1 1 0 0 1 1-.9h5.500a1.500 1.500 0 0 1 1.500 1.500V23a4 4 0 0 1-4 4H8a4 4 0 0 1-4-4v-7.500Z" fill="#3d8bfd" />
    <path d="M4 21.500V23a4 4 0 0 0 4 4h16a4 4 0 0 0 4-4v-1.500c0 1.900-1.800 3-4 3H8c-2.200 0-4-1.100-4-3Z" fill="#2264d1" />
    <path d="M6.500 16.800h3" stroke="#a9ceff" strokeWidth="1.600" strokeLinecap="round" />
  </Pic>
);
export const HistoryPic = ({ size }: P) => (
  <Pic size={size}>
    <circle cx="16" cy="17" r="11" fill="#6d3fd1" />
    <circle cx="16" cy="15.600" r="11" fill="#9a6bff" />
    <circle cx="16" cy="15.600" r="7.900" fill="#fff" />
    <path d="M16 11v4.900l3.300 2" stroke="#4b2a99" strokeWidth="2.100" strokeLinecap="round" strokeLinejoin="round" />
    <path d="M8.300 10.300a9.300 9.300 0 0 1 4-3.500" stroke="#d9c7ff" strokeWidth="1.600" strokeLinecap="round" />
  </Pic>
);
export const RoutinesPic = ({ size }: P) => (
  <Pic size={size}>
    <rect x="4.500" y="7" width="23" height="21" rx="5" fill="#148a62" />
    <rect x="4.500" y="6" width="23" height="20" rx="5" fill="#fff" />
    <path d="M4.500 11a5 5 0 0 1 5-5h13a5 5 0 0 1 5 5v1.500h-23V11Z" fill="#27b985" />
    <path d="M10.500 4v4M21.500 4v4" stroke="#0f6f4e" strokeWidth="2.400" strokeLinecap="round" />
    <path d="m11.500 19 3 3 6-6" stroke="#27b985" strokeWidth="2.600" strokeLinecap="round" strokeLinejoin="round" />
  </Pic>
);
export const MapPic = ({ size }: P) => (
  <Pic size={size}>
    <path d="M3 12.500c0 3 2.200 6.500 5.500 6.500S14 15.500 14 12.500H3Z" fill="#c9713c" />
    <ellipse cx="8.500" cy="12" rx="6" ry="2.700" fill="#5fc47a" />
    <path d="M17 9c0 2.500 1.900 5.500 4.700 5.500S26.500 11.500 26.500 9H17Z" fill="#8a5fd6" />
    <ellipse cx="21.700" cy="8.600" rx="5.200" ry="2.300" fill="#c9a8ff" />
    <path d="M14 22.500c0 2.800 2.200 6 5.500 6s5.500-3.200 5.500-6H14Z" fill="#d8894a" />
    <ellipse cx="19.500" cy="22" rx="6" ry="2.700" fill="#ffd27a" />
  </Pic>
);
export const PairPic = ({ size }: P) => (
  <Pic size={size}>
    <rect x="4" y="5" width="24" height="23" rx="6" fill="#d2491a" /><rect x="4" y="4" width="24" height="22" rx="6" fill="#ff7a45" />
    <path d="M10 13v-3h3M19 10h3v3M22 17v3h-3M13 20h-3v-3" stroke="#fff" strokeWidth="2.200" strokeLinecap="round" strokeLinejoin="round" /><rect x="14" y="13" width="4" height="4" rx="1" fill="#fff" />
  </Pic>
);
export const BellPic = ({ size }: P) => (
  <Pic size={size}>
    <path d="M13 25h6a3 3 0 0 1-6 0Z" fill="#b87400" /><path d="M16 4a8 8 0 0 0-8 8v4.500L5.800 20.600A1.700 1.700 0 0 0 7.300 23h17.400a1.700 1.700 0 0 0 1.500-2.400L24 16.500V12a8 8 0 0 0-8-8Z" fill="#ffb92e" />
    <path d="M11.300 11.800A5 5 0 0 1 14 8" stroke="#fff1c9" strokeWidth="1.900" strokeLinecap="round" />
  </Pic>
);
export const WordsPic = ({ size }: P) => (
  <Pic size={size}>
    <path d="M5 11a6 6 0 0 1 6-6h10a6 6 0 0 1 6 6v6a6 6 0 0 1-6 6h-5l-5.300 4.300A1 1 0 0 1 9 26.500V22.700A6 6 0 0 1 5 17v-6Z" fill="#29a9e0" />
    <circle cx="11.500" cy="14" r="1.700" fill="#fff" /><circle cx="16" cy="14" r="1.700" fill="#fff" /><circle cx="20.500" cy="14" r="1.700" fill="#fff" />
  </Pic>
);
export const VoicePic = ({ size }: P) => (
  <Pic size={size}>
    <circle cx="16" cy="17" r="12" fill="#b32d78" /><circle cx="16" cy="15.500" r="12" fill="#ef5da8" />
    <path d="M10 13.500v4M14 10.500v10M18 12v7M22 14v3" stroke="#fff" strokeWidth="2.200" strokeLinecap="round" />
  </Pic>
);
export const FolderPic = ({ size }: P) => (
  <Pic size={size}>
    <path d="M4 9a3 3 0 0 1 3-3h5.200a3 3 0 0 1 2.200 1l1.600 1.800H25a3 3 0 0 1 3 3V24a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V9Z" fill="#138f7d" />
    <path d="M4 14a2.500 2.500 0 0 1 2.500-2.500h19A2.500 2.500 0 0 1 28 14v9a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3v-9Z" fill="#2fc7ae" /><path d="M8 15h6" stroke="#c9fff5" strokeWidth="1.800" strokeLinecap="round" />
  </Pic>
);
export const ToolsPic = ({ size }: P) => (
  <Pic size={size}>
    <rect x="4" y="5" width="11" height="11" rx="3.500" fill="#7d8cff" /><rect x="17" y="5" width="11" height="11" rx="3.500" fill="#ff9d5c" />
    <rect x="4" y="18" width="11" height="11" rx="3.500" fill="#48c98f" /><rect x="17" y="18" width="11" height="11" rx="3.500" fill="#f26a9b" />
  </Pic>
);

/** A computer with its own colour on the screen. */
export function ComputerPic({ size = 40, hue = 24, awake = true }: P & { hue?: number; awake?: boolean }) {
  return (
    <Pic size={size}>
      <rect x="5" y="6" width="22" height="16" rx="3" fill={`hsl(${hue} 32% 28%)`} />
      <rect x="6.800" y="7.800" width="18.400" height="12.400" rx="1.600" fill={awake ? `hsl(${hue} 88% 64%)` : `hsl(${hue} 14% 46%)`} />
      {awake && <path d="M6.800 9.400a1.600 1.600 0 0 1 1.600-1.600h9L9.500 20.200H8.400a1.600 1.600 0 0 1-1.600-1.600V9.400Z" fill="#fff" fillOpacity=".28" />}
      <path d="M3 23.500h26a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3Z" fill={`hsl(${hue} 24% 74%)`} /><path d="M13 23.500h6a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1Z" fill={`hsl(${hue} 20% 54%)`} />
    </Pic>
  );
}
export const CodePic = ({ size }: P) => (
  <Pic size={size}>
    <rect x="3.500" y="6" width="25" height="22" rx="6" fill="#25304f" /><rect x="3.500" y="5" width="25" height="21" rx="6" fill="#3f5189" />
    <path d="M3.500 11a6 6 0 0 1 6-6h13a6 6 0 0 1 6 6H3.500Z" fill="#6c83c9" /><circle cx="8.500" cy="8.200" r="1.200" fill="#ff8a6b" /><circle cx="12.300" cy="8.200" r="1.200" fill="#ffd166" />
    <path d="m9 15 3.300 3L9 21" stroke="#fff" strokeWidth="2.200" strokeLinecap="round" strokeLinejoin="round" /><path d="M15.500 21.200h6" stroke="#8ff0c0" strokeWidth="2.200" strokeLinecap="round" />
  </Pic>
);
