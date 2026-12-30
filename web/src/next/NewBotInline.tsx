import { lazy, Suspense, useState, type FormEvent } from "react";
import { X } from "lucide-react";
import { store, useStore } from "./store/clientStore";
import { go } from "./store/router";
import type { BotShape } from "./store/types";
import { BotMark } from "./ui/BotMark";
import { CHARACTERS } from "./ui/characters";

const AddBot = lazy(() => import("./everyday/ShareBot").then((m) => ({ default: m.AddBot })));

const SHAPES: BotShape[] = ["lumi", "pip", "nova", "bolt", "hex", "rex", "orb", "milo", "ink", "cap", "fin", "dune"];
const COLORS = ["#2563EB", "#D9531E", "#159957", "#7C4DFF", "#D62E49", "#C99600", "#0F9680", "#4C6A7B"];

export function NewBotInline({
  onClose,
  onCreated,
}: {
  onClose: () => void;
  onCreated: () => void;
}) {
  const busy = useStore((s) => Boolean(s.busyAction["bot:create"]));
  const [name, setName] = useState("");
  // A different character each time, so a new bot rarely looks like the last one.
  const [shape, setShape] = useState<BotShape>(() => SHAPES[Math.floor(Math.random() * SHAPES.length)]!);
  const [color, setColor] = useState(() => COLORS[Math.floor(Math.random() * COLORS.length)]!);
  const [job, setJob] = useState("");
  const [fromFriend, setFromFriend] = useState(false);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || busy) return;
    const trimmedJob = job.trim();
    const created = await store.createBot({
      name: name.trim(),
      model_3d: shape,
      colors: {
        primary: color,
        secondary: "#18181E",
        accent: color,
        eyes: "#141311",
        bg: "transparent",
        finish: "glossy",
      },
      tagline: trimmedJob.slice(0, 100),
      instructions: trimmedJob,
    });
    if (created) {
      onCreated();
      go(`/bot/${encodeURIComponent(created.id)}`);
    }
  };

  if (fromFriend) return <Suspense fallback={null}><AddBot onClose={onCreated} /></Suspense>;

  return (
    <form className="tm-new-bot" onSubmit={submit} data-testid="new-bot-form">
      <div className="tm-new-bot-head">
        <span>New bot</span>
        <button type="button" className="tm-icon-btn" aria-label="Cancel new bot" onClick={onClose}>
          <X size={14} aria-hidden />
        </button>
      </div>

      <input
        className="tm-input"
        value={name}
        onChange={(e) => setName(e.target.value)}
        placeholder="Name"
        maxLength={60}
        autoFocus
        aria-label="Bot name"
        data-testid="new-bot-name"
      />

      <div className="tm-new-bot-looks" role="radiogroup" aria-label="Choose a look">
        {SHAPES.map((s) => (
          <button
            key={s}
            type="button"
            role="radio"
            aria-checked={shape === s}
            aria-label={CHARACTERS[s].name}
            data-tip={CHARACTERS[s].name}
            className={`tm-new-bot-shape ${shape === s ? "is-picked" : ""}`}
            onClick={() => setShape(s)}
          >
            <BotMark shape={s} color={color} size={34} flat />
          </button>
        ))}
      </div>

      <div className="tm-new-bot-colors" role="radiogroup" aria-label="Choose a colour">
        {COLORS.map((hex) => (
          <button
            key={hex}
            type="button"
            role="radio"
            aria-checked={color === hex}
            aria-label={hex}
            className={`tm-swatch ${color === hex ? "is-picked" : ""}`}
            style={{ background: hex }}
            onClick={() => setColor(hex)}
          />
        ))}
      </div>

      <textarea
        className="tm-textarea"
        rows={2}
        value={job}
        onChange={(e) => setJob(e.target.value)}
        placeholder="Job in one sentence"
        maxLength={240}
        aria-label="Bot job"
        data-testid="new-bot-job"
      />

      <button type="button" className="tm-btn-text tm-new-bot-friend" onClick={() => setFromFriend(true)} data-testid="new-bot-friend">I have a link from a friend</button>
      <div className="tm-new-bot-foot">
        <button type="button" className="tm-btn-text" onClick={onClose}>Cancel</button>
        <button type="submit" className="tm-btn-accent" disabled={busy || !name.trim()} data-testid="new-bot-submit">
          {busy ? "Creating…" : "Create"}
        </button>
      </div>
    </form>
  );
}
