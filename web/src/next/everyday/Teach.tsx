import { Pencil, Play, Plus, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { store } from "../store/clientStore";
import { filesAreHere } from "../ui/filesHere";
import { Sheet } from "../ui/Sheet";
import { everyday, problem, type Recipe, type Watching } from "./everydayApi";
import "./everyday.css";

type Page = { at: "list" } | { at: "watch" } | { at: "writing" } | { at: "edit"; recipe: Recipe; plain?: boolean } | { at: "run"; recipe: Recipe };

/** What a bot was shown, to do again, and showing it something new. */
export function Teach({ botId, botName, onClose }: { botId: string; botName: string; onClose: () => void }) {
  const [page, setPage] = useState<Page>({ at: "list" });
  const [recipes, setRecipes] = useState<Recipe[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async () => {
    try {
      setRecipes((await everyday.recipes(botId)).recipes);
    } catch (e) {
      setRecipes([]);
      setError(problem(e, "What it was shown could not be read."));
    }
  }, [botId]);
  useEffect(() => {
    void load();
    // It may still be watching from before this was opened.
    void everyday.watching().then(({ watching }) => { if (watching?.bot_id === botId) setPage({ at: "watch" }); }).catch(() => undefined);
  }, [load, botId]);

  const show = async () => {
    setError(null);
    try {
      await everyday.show(botId);
      setPage({ at: "watch" });
    } catch (e) {
      setError(problem(e, "It could not start watching."));
    }
  };
  const finish = useCallback(async () => {
    setPage({ at: "writing" });
    try {
      const { recipe, by_model } = await everyday.finishShow();
      setPage({ at: "edit", recipe, plain: !by_model });
    } catch (e) {
      setError(problem(e, "It could not be written down."));
      setPage({ at: "list" });
    }
  }, []);
  const run = async (recipe: Recipe, inputs: Record<string, string>) => {
    try {
      await everyday.runRecipe(recipe.id, inputs);
      void store.refreshLight();
      onClose();
    } catch (e) {
      setError(problem(e, "It could not start."));
    }
  };

  if (page.at === "watch") return <Watch botName={botName} onDone={finish} onCancel={() => { void everyday.cancelShow(); setPage({ at: "list" }); }} />;
  if (page.at === "writing") {
    return (
      <Sheet title="Writing it down" onClose={onClose} testId="teach">
        <p className="tm-ed-wait" role="status">{botName} turns what you showed into steps you can read.</p>
      </Sheet>
    );
  }
  if (page.at === "edit") return <Edit key={page.recipe.id} recipe={page.recipe} plain={page.plain} botName={botName} onBack={() => { void load(); setPage({ at: "list" }); }} onClose={onClose} />;
  if (page.at === "run") return <Run recipe={page.recipe} error={error} onRun={(inputs) => run(page.recipe, inputs)} onBack={() => setPage({ at: "list" })} />;

  return (
    <Sheet
      title={recipes?.length ? `What ${botName} learned from you` : `Show ${botName} once`}
      lead={recipes?.length ? undefined : "Do something the way you always do. It watches which buttons you press and what you type, and next time it does it for you."}
      onClose={onClose}
      testId="teach"
      foot={filesAreHere()
        ? <button type="button" className="tm-btn-accent" onClick={() => void show()} data-testid="teach-start"><Plus size={14} aria-hidden /><span>Show something new</span></button>
        : <span className="tm-sheet-lead">To show something new, open Taskmaster on the computer itself.</span>}
    >
      {error && <p className="tm-problem" role="alert">{error}</p>}
      {recipes && recipes.length > 0 ? (
        <ul className="tm-ed-recipes">
          {recipes.map((r) => (
            <li key={r.id}>
              <button type="button" className="tm-ed-recipe" onClick={() => (r.inputs.length ? setPage({ at: "run", recipe: r }) : void run(r, {}))}>
                <span className="tm-ed-play"><Play size={14} fill="currentColor" aria-hidden /></span>
                <span><strong>{r.name}</strong><small>{r.steps.length === 1 ? "1 step" : `${r.steps.length} steps`}{r.runs > 0 && ` · done ${r.runs === 1 ? "once" : `${r.runs} times`}`}</small></span>
              </button>
              <button type="button" className="tm-icon-btn" aria-label={`Change ${r.name}`} onClick={() => setPage({ at: "edit", recipe: r })}><Pencil size={14} aria-hidden /></button>
              <button type="button" className="tm-icon-btn" aria-label={`Forget ${r.name}`} onClick={() => void everyday.removeRecipe(r.id).then(load, (e) => setError(problem(e, "It could not be removed.")))}><Trash2 size={14} aria-hidden /></button>
            </li>
          ))}
        </ul>
      ) : recipes && (
        <ul className="tm-ed-facts">
          <li>It sees names of buttons and fields, as words. It takes no pictures.</li>
          <li>Passwords, codes and card numbers are never read.</li>
          <li>You read the steps and change them before anything is kept.</li>
        </ul>
      )}
    </Sheet>
  );
}

function Watch({ botName, onDone, onCancel }: { botName: string; onDone: () => void; onCancel: () => void }) {
  const [seen, setSeen] = useState<Watching | null>(null);
  const [note, setNote] = useState("");
  const finish = useRef(onDone);
  finish.current = onDone;
  // One small answer from this computer, about once a second, only while something is shown.
  useEffect(() => {
    let over = false;
    let timer = 0;
    const look = async () => {
      const now = await everyday.watching().catch(() => undefined);
      if (over) return;
      if (now && (!now.watching || now.watching.done)) return finish.current();
      if (now) setSeen(now.watching);
      timer = window.setTimeout(look, 800);
    };
    void look();
    return () => { over = true; window.clearTimeout(timer); };
  }, []);
  const add = (e: FormEvent) => {
    e.preventDefault();
    if (!note.trim()) return;
    void everyday.note(note.trim());
    setNote("");
  };
  return (
    <Sheet
      title={`${botName} is watching`}
      lead="Go to the app or website and do it now. Come back here when you are done, or press Done in the corner of your screen."
      onClose={onCancel}
      testId="teach-watch"
      foot={<><button type="button" className="tm-btn-text" onClick={onCancel}>Cancel</button><button type="button" className="tm-btn-accent" onClick={onDone} data-testid="teach-done">Done</button></>}
    >
      <div className="tm-ed-seen" role="log" aria-label="Seen so far">
        {seen?.last.length ? seen.last.map((line, i) => <p key={`${seen.count - seen.last.length + i}`}>{line}</p>) : <p className="is-quiet">Nothing seen yet.</p>}
      </div>
      {seen && !seen.browser && <p className="tm-sheet-lead">Websites are seen best in Chrome with the Taskmaster extension connected. It is under Settings, Connections.</p>}
      <form className="tm-ed-note" onSubmit={add}>
        <input className="tm-input" value={note} onChange={(e) => setNote(e.target.value)} placeholder="Say why, or what is different each time" aria-label="A note for the bot" maxLength={500} />
        <button type="submit" className="tm-btn-subtle" disabled={!note.trim()}>Add</button>
      </form>
    </Sheet>
  );
}

function Edit({ recipe, plain, botName, onBack, onClose }: { recipe: Recipe; plain?: boolean; botName: string; onBack: () => void; onClose: () => void }) {
  const [name, setName] = useState(recipe.name);
  const [steps, setSteps] = useState(recipe.steps.join("\n"));
  const [inputs, setInputs] = useState(recipe.inputs);
  const [error, setError] = useState<string | null>(null);
  const save = async (e: FormEvent) => {
    e.preventDefault();
    try {
      await everyday.saveRecipe({ id: recipe.id, bot_id: recipe.bot_id, name, steps: steps.split("\n").map((s) => s.trim()).filter(Boolean), inputs });
      onBack();
    } catch (err) {
      setError(problem(err, "It could not be saved."));
    }
  };
  return (
    <Sheet
      title={recipe.id ? "Change the steps" : "Is this right?"}
      lead={plain ? `${botName}’s engine did not answer, so this is what was seen, line by line. Take out what does not matter.` : `This is what ${botName} will do next time. Change anything.`}
      onClose={onClose}
      testId="teach-edit"
      foot={<><button type="button" className="tm-btn-text" onClick={onBack}>{recipe.id ? "Back" : "Throw away"}</button><button type="submit" form="tm-teach-edit" className="tm-btn-accent" disabled={!name.trim() || !steps.trim()}>Keep it</button></>}
    >
      <form id="tm-teach-edit" className="tm-ed-form" onSubmit={save}>
        <label className="tm-field">Name<input className="tm-input" value={name} onChange={(e) => setName(e.target.value)} maxLength={60} /></label>
        <label className="tm-field">Steps, one on each line<textarea className="tm-textarea" rows={Math.min(12, Math.max(5, steps.split("\n").length + 1))} value={steps} onChange={(e) => setSteps(e.target.value)} /></label>
        <fieldset className="tm-ed-inputs">
          <legend>Different each time</legend>
          {inputs.map((input, i) => (
            <div key={i}>
              <input className="tm-input" aria-label="What it is" placeholder="What" value={input.name} maxLength={50} onChange={(e) => setInputs(inputs.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)))} />
              <input className="tm-input" aria-label={`Usual value of ${input.name || "this"}`} placeholder="Usual value" value={input.example} maxLength={300} onChange={(e) => setInputs(inputs.map((x, j) => (j === i ? { ...x, example: e.target.value } : x)))} />
              <button type="button" className="tm-icon-btn" aria-label={`Remove ${input.name || "this"}`} onClick={() => setInputs(inputs.filter((_, j) => j !== i))}><X size={14} aria-hidden /></button>
            </div>
          ))}
          {inputs.length < 8 && <button type="button" className="tm-btn-text" onClick={() => setInputs([...inputs, { name: "", example: "" }])}>Add one</button>}
        </fieldset>
        {error && <p className="tm-problem" role="alert">{error}</p>}
      </form>
    </Sheet>
  );
}

function Run({ recipe, error, onRun, onBack }: { recipe: Recipe; error: string | null; onRun: (inputs: Record<string, string>) => Promise<void>; onBack: () => void }) {
  const [values, setValues] = useState<Record<string, string>>(() => Object.fromEntries(recipe.inputs.map((i) => [i.name, i.example])));
  const [busy, setBusy] = useState(false);
  return (
    <Sheet
      title={recipe.name}
      onClose={onBack}
      testId="teach-run"
      foot={<><button type="button" className="tm-btn-text" onClick={onBack}>Back</button><button type="submit" form="tm-teach-run" className="tm-btn-accent" disabled={busy}>{busy ? "Starting…" : "Start"}</button></>}
    >
      <form id="tm-teach-run" className="tm-ed-form" onSubmit={(e) => { e.preventDefault(); setBusy(true); void onRun(values).finally(() => setBusy(false)); }}>
        {recipe.inputs.map((i) => (
          <label key={i.name} className="tm-field">{i.name}<input className="tm-input" value={values[i.name] ?? ""} onChange={(e) => setValues({ ...values, [i.name]: e.target.value })} /></label>
        ))}
        {error && <p className="tm-problem" role="alert">{error}</p>}
      </form>
    </Sheet>
  );
}
