import { FolderOpen, HardDrive, Laptop } from "lucide-react";
import { useState, type CSSProperties } from "react";
import { FilePicker } from "../ui/FilePicker";
import { sizeText } from "../ui/files";
import { problem } from "../everyday/everydayApi";
import { longMemory, type MemoryStatus, type Place } from "./memoryApi";

const GB = 1024 ** 3;
const STEPS = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000];
/** Measured: a paragraph with its words and its meaning takes about 3 KB. */
const paragraphs = (gb: number) => {
  const n = (gb * GB) / 3000;
  return n >= 1e6 ? `${Math.round(n / 1e6)} million` : `${Math.round(n / 1e5) * 100} thousand`;
};

/** Where the memory goes, and how much of that place it may take. */
export function PlaceChooser({ places, action = "Keep it here", onDone }: { places: Place[]; action?: string; onDone: (next: MemoryStatus) => void }) {
  const [own, setOwn] = useState<string | null>(null);
  const [chosen, setChosen] = useState(places[0]?.path ?? "");
  const [step, setStep] = useState(2);
  const [choosing, setChoosing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const at = places.find((p) => p.path === chosen);
  // A gigabyte stays free on every disk.
  const most = at ? Math.max(0, STEPS.findLastIndex((gb) => (gb + 1) * GB <= at.free)) : STEPS.length - 1;
  const gb = STEPS[Math.min(step, most)]!;
  const keep = async () => {
    setBusy(true);
    setError(null);
    try {
      onDone(await longMemory.change({ place: chosen, limit_gb: gb }));
    } catch (e) {
      setError(problem(e, "It could not be put there."));
    }
    setBusy(false);
  };
  return (
    <div className="tm-place">
      <div className="tm-place-list" role="radiogroup" aria-label="Where to keep it">
        {places.map((p, n) => (
          <button key={p.path} type="button" role="radio" aria-checked={chosen === p.path} className="tm-place-card" onClick={() => setChosen(p.path)} data-testid="memory-place">
            {n === 0 ? <Laptop size={18} strokeWidth={1.7} aria-hidden /> : <HardDrive size={18} strokeWidth={1.7} aria-hidden />}
            <strong>{p.name}</strong>
            <small>{sizeText(p.free)} free</small>
            <span className="tm-place-room" aria-hidden>
              <i style={{ width: `${100 - (p.free / p.total) * 100}%` }} />
              {chosen === p.path && <b style={{ width: `${Math.max(1.5, (gb * GB * 100) / p.total)}%` }} />}
            </span>
          </button>
        ))}
        <button type="button" role="radio" aria-checked={chosen === own} className="tm-place-card" onClick={() => setChoosing(true)}>
          <FolderOpen size={18} strokeWidth={1.7} aria-hidden />
          <strong>{own ? own.split(/[\\/]/).at(-1) : "Another folder"}</strong>
          <small>{own ? "Your own choice" : "Choose one"}</small>
        </button>
      </div>
      <label className="tm-place-size">
        <span>It may take up to <strong>{gb >= 1000 ? "1 TB" : `${gb} GB`}</strong></span>
        <input type="range" min={0} max={most} value={Math.min(step, most)} onChange={(e) => setStep(Number(e.target.value))} aria-valuetext={`${gb} gigabytes`} style={{ "--part": `${most ? (Math.min(step, most) / most) * 100 : 100}%` } as CSSProperties} data-testid="memory-size" />
        <small>Room for about {paragraphs(gb)} paragraphs</small>
      </label>
      {error && <p className="tm-problem" role="alert">{error}</p>}
      <button type="button" className="tm-btn-accent" disabled={busy || !chosen} onClick={() => void keep()} data-testid="memory-keep">{busy ? "Setting it up…" : action}</button>
      {choosing && <FilePicker title="Where should the memory be?" action="Use this folder" onFolder={(path) => { setOwn(path); setChosen(path); setChoosing(false); }} onClose={() => setChoosing(false)} />}
    </div>
  );
}
