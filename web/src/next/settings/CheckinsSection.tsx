import { Select } from "../ui/Select";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type ComputerSettings } from "../../api";
import { store, useStore } from "../store/clientStore";
import { selectBotMap, selectBotName } from "../store/selectors";
import { BotMark } from "../ui/BotMark";
import { SectionEmpty, SectionError, SectionLoading, SettingSubsection, SettingSwitch } from "./sectionShared";

const TIME = /^([01]\d|2[0-3]):[0-5]\d$/;
const DEFAULT_TIME = "08:30";
const DEFAULT_QUIET = "22:00-07:00";
const DEFAULT_LIMIT = 3;
const LIMITS = [1, 2, 3, 5, 10];

function quietOf(value?: string): [string, string] {
  const [from = "", to = ""] = (value ?? "").split("-").map((t) => t.trim());
  return TIME.test(from) && TIME.test(to) ? [from, to] : (DEFAULT_QUIET.split("-") as [string, string]);
}

/** Share of the day in percent, midnight to midnight. */
function share(time: string): number {
  const [h = 0, m = 0] = time.split(":").map(Number);
  return ((h * 60 + m) / 1440) * 100;
}

/** The day line again: broken where bots stay quiet, with the bot standing where it speaks up. */
function QuietDay({ time, from, to }: { time: string | null; from: string; to: string }) {
  const bots = useStore((s) => s.bots);
  const defaultBotId = useStore((s) => s.defaultBotId);
  const bot = bots.find((b) => b.id === defaultBotId) ?? null;
  const [a, b] = [share(from), share(to)];
  const quiet = a < b ? [[a, b]] : [[0, b], [a, 100]];
  const awake = a < b ? [[0, a], [b, 100]] : [[b, a]];
  const at = time ? share(time) : null;
  const asleep = at !== null && quiet.some(([s, e]) => at >= s! && at < e!);
  return (
    <div className="tm-quiet-day" aria-hidden data-testid="quiet-day">
      {awake.map(([s, e]) => <span key={`a${s}`} className="tm-quiet-day-awake" style={{ left: `${s}%`, width: `${e! - s!}%` }} />)}
      {quiet.map(([s, e]) => <span key={`q${s}`} className="tm-quiet-day-quiet" style={{ left: `${s}%`, width: `${e! - s!}%` }} />)}
      {[[to, b], [from, a]].map(([label, x]) => (
        <span key={label} className="tm-quiet-day-time tm-tabular" style={{ left: `clamp(16px, ${x}%, calc(100% - 16px))` }}>{label}</span>
      ))}
      {at !== null && (
        <span className="tm-quiet-day-bot" style={{ left: `clamp(16px, ${at}%, calc(100% - 16px))` }}>
          <BotMark bot={bot} state={asleep ? "asleep" : "rest"} size={36} />
        </span>
      )}
    </div>
  );
}

/** Kept when the person leaves the field or presses Enter, so half a time is never saved. */
function TimeField({ id, label, value, onSave }: { id: string; label: string; value: string; onSave: (next: string) => void }) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    if (draft === value) return;
    if (TIME.test(draft)) onSave(draft);
    else setDraft(value);
  };
  return (
    <input
      id={id}
      type="time"
      className="tm-input tm-time tm-tabular"
      aria-label={label}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => e.key === "Enter" && commit()}
      data-testid={id}
    />
  );
}

export function CheckinsSection() {
  const bots = useStore((s) => s.bots);
  const ready = useStore((s) => s.ready);
  const defaultBotId = useStore((s) => s.defaultBotId);
  const [settings, setSettings] = useState<ComputerSettings | null>(null);
  const [loadError, setLoadError] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  /** What the daemon last confirmed, and what the newest save asked for. */
  const kept = useRef<ComputerSettings | null>(null);
  const wanted = useRef<ComputerSettings | null>(null);
  const turn = useRef(0);

  const load = useCallback(async () => {
    setLoadError(false);
    try {
      const got = await api.computerSettings();
      kept.current = wanted.current = got;
      setSettings(got);
    } catch {
      setLoadError(true);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const save = async (patch: Partial<ComputerSettings>, note?: string) => {
    if (!wanted.current) return;
    const mine = ++turn.current;
    const next = { ...wanted.current, ...patch };
    wanted.current = next;
    setSettings(next);
    setProblem(null);
    try {
      const saved = await api.updateComputerSettings(next);
      kept.current = saved;
      if (mine !== turn.current) return;
      wanted.current = saved;
      setSettings(saved);
      if (note) store.pushNotice(note);
    } catch {
      if (mine !== turn.current) return;
      wanted.current = kept.current;
      setSettings(kept.current);
      setProblem("Couldn’t save that. Try again.");
    }
  };

  if (loadError) return <SectionError message="Couldn’t load check-ins." onRetry={() => void load()} />;
  if (!settings) return <SectionLoading label="Loading check-ins…" />;

  const known = [settings.checkins_enabled, settings.checkin_time, settings.checkin_quiet, settings.checkin_daily_limit];
  if (known.every((v) => v === undefined)) {
    return (
      <div className="tm-settings-section-body" data-testid="settings-check-ins">
        <SectionEmpty
          title="Check-ins aren’t available yet."
          detail="The Taskmaster on this computer is older than this screen. Update it under Advanced."
          testId="checkins-unavailable"
        />
      </div>
    );
  }

  const on = settings.checkins_enabled === true;
  const time = TIME.test(settings.checkin_time ?? "") ? settings.checkin_time! : DEFAULT_TIME;
  const [from, to] = quietOf(settings.checkin_quiet);
  const limit = settings.checkin_daily_limit || DEFAULT_LIMIT;
  const limits = LIMITS.includes(limit) ? LIMITS : [...LIMITS, limit].sort((x, y) => x - y);
  const speaker = selectBotName(selectBotMap(bots), defaultBotId, ready);
  const inQuiet = from < to ? time >= from && time < to : time >= from || time < to;

  const saveQuiet = (nextFrom: string, nextTo: string) => {
    if (nextFrom === nextTo) {
      setProblem("Quiet hours need a different start and end.");
      return;
    }
    void save({ checkin_quiet: `${nextFrom}-${nextTo}` }, `Quiet from ${nextFrom} to ${nextTo}.`);
  };

  return (
    <div className="tm-settings-section-body" data-testid="settings-check-ins">
      {problem && <SectionError message={problem} />}
      <QuietDay time={on ? time : null} from={from} to={to} />

      <SettingSubsection
        title="Morning catch-up"
        description={`A short message from ${speaker}: what finished, failed, needs you or is promised today.`}
      >
        <div className="tm-setting-group">
          <div className="tm-setting-row is-switch-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Send a morning catch-up</div>
              <p className="tm-setting-desc">On a day with nothing to say, no message comes.</p>
            </div>
            <SettingSwitch
              checked={on}
              label="Send a morning catch-up"
              onChange={(next) => void save({ checkins_enabled: next })}
              testId="checkins-switch"
            />
          </div>
          {on && (
            <div className="tm-setting-row is-switch-row">
              <div className="tm-setting-copy">
                <label className="tm-setting-label" htmlFor="checkin-time">Time</label>
                {inQuiet && <p className="tm-setting-desc" role="status">This is inside your quiet hours.</p>}
              </div>
              <TimeField
                id="checkin-time"
                label="Catch-up time"
                value={time}
                onSave={(next) => void save({ checkin_time: next }, `Catch-up set for ${next}.`)}
              />
            </div>
          )}
        </div>
      </SettingSubsection>

      <SettingSubsection
        title="When bots write first"
        description="For everything a bot starts by itself. Approvals, and failures of things you asked for, always come through."
      >
        <div className="tm-setting-group">
          <div className="tm-setting-row" role="group" aria-label="Quiet hours">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Quiet hours</div>
              <p className="tm-setting-desc">
                {on ? "What is held back joins the next catch-up." : "Bots don’t write first between these times."}
              </p>
            </div>
            <div className="tm-time-pair">
              <TimeField id="checkin-quiet-from" label="Quiet from" value={from} onSave={(next) => saveQuiet(next, to)} />
              <span aria-hidden>to</span>
              <TimeField id="checkin-quiet-to" label="Quiet until" value={to} onSave={(next) => saveQuiet(from, next)} />
            </div>
          </div>
          <div className="tm-setting-row is-switch-row">
            <div className="tm-setting-copy">
              <label className="tm-setting-label" htmlFor="checkin-limit">Most messages a day</label>
            </div>
            <Select
              id="checkin-limit"
              className="tm-select tm-time tm-tabular"
              value={String(limit)}
              onChange={(v) => void save({ checkin_daily_limit: Number(v) })}
              data-testid="checkin-limit"
              options={limits.map((n) => ({ value: String(n), label: String(n) }))}
            />
          </div>
        </div>
      </SettingSubsection>
    </div>
  );
}
