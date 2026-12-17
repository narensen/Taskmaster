import { useLayoutEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, X } from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type BotUpsertPayload,
  type ColorThemePreset,
} from "../api";
import { welcomeCards } from "./botWelcome";
import { BotAvatar } from "./BotAvatar";
import { toast } from "../overlay";
import { keys, refreshProvider, useProviders } from "../query";
import "../pages/Bots.css";

interface BotEditorProps {
  open: boolean;
  bot: Bot | null;
  bots?: Bot[];
  initialInstructions?: string;
  focusWelcome?: boolean;
  capabilities?: BotCapabilityMeta[];
  avatars?: AvatarPreset[];
  colorPresets?: ColorThemePreset[];
  onClose: () => void;
  onSaved: (bot: Bot) => void;
  onDeleted?: (id: string) => void;
}

export function BotEditorModal(props: BotEditorProps) {
  return props.open ? <BotEditor key={props.bot?.id} {...props} /> : null;
}

function nameKey(name: string) {
  return name.trim().replace(/\s+/g, " ").toLowerCase();
}

function toggle(items: string[], id: string) {
  return items.includes(id) ? items.filter((item) => item !== id) : [...items, id];
}

const voices = ["alloy", "nova", "echo", "onyx"];

function BotEditor({
  bot, bots, initialInstructions, focusWelcome, avatars = [], capabilities = [], onClose, onSaved, onDeleted,
}: BotEditorProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const promptField = useRef<HTMLTextAreaElement>(null);
  const nameField = useRef<HTMLInputElement>(null);
  const [saving, setSaving] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState("");
  const [prompts, setPrompts] = useState(() => bot ? welcomeCards(bot).map(card => card.prompt).join("\n") : "");
  const [showAccess, setShowAccess] = useState(false);
  // The daemon merges a partial update. Only send fields the person touched.
  // Creation must opt out explicitly because omitted capabilities default to all.
  const [patch, setPatch] = useState<BotUpsertPayload>(() => bot ? {} : {
    capabilities: [],
    custom_mcps: [],
    instructions: initialInstructions ?? "",
  });
  const {
    name = "", instructions = "", capabilities: enabled = [], custom_mcps: connectors = [],
    harness = "", model = "", voice = "", auto_speak: autoSpeak = false,
  } = { ...bot, ...patch };
  const names = useMemo(() => new Set(
    bots?.filter((item) => item.id !== bot?.id).map((item) => nameKey(item.name)),
  ), [bots, bot?.id]);
  const duplicate = names.has(nameKey(name));
  const providers = useProviders();
  const installed = providers.data?.filter((p) => p.installed) ?? [];
  const provider = installed.find((p) => p.id === harness);
  const servers = useQuery({
    queryKey: keys.mcpServers,
    queryFn: api.mcpServers,
    enabled: showAccess,
    staleTime: 30_000,
    retry: false,
  });
  const allConnectors = connectors.includes("*");
  const connectorNames = useMemo(() => {
    const options = new Map<string, string>();
    for (const server of servers.data ?? []) {
      if (server.enabled && server.name !== "*") options.set(server.name.toLowerCase(), server.name);
    }
    // Previously saved grants survive unavailable or renamed connections.
    for (const id of connectors) {
      if (id !== "*") options.set(id.toLowerCase(), id);
    }
    return [...options.values()];
  }, [servers.data, connectors]);

  useLayoutEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    (focusWelcome ? promptField : nameField).current?.focus();
    return () => modal.close();
  }, [focusWelcome]);

  function update(fields: BotUpsertPayload) {
    setPatch((prev) => ({ ...prev, ...fields }));
    setError("");
    setConfirming(false);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (saving || (!confirming && (!name.trim() || duplicate))) return;
    setSaving(true);
    setError("");
    try {
      if (confirming && bot && !bot.builtin) {
        await api.deleteBot(bot.id);
        toast(`Deleted ${bot.name}`);
        onDeleted?.(bot.id);
      } else {
        const result = confirming && bot
          ? await api.resetBot(bot.id)
          : bot ? await api.updateBot(bot.id, patch.custom_mcps ? { ...patch, expected_custom_mcps: bot.custom_mcps ?? [] } : patch) : await api.saveBot(patch);
        toast(`${confirming ? "Reset" : bot ? "Updated" : "Created"} ${result.bot.name}`);
        onSaved(result.bot);
      }
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
      onClose();
    } catch (err) {
      if (err instanceof Error && /connector access changed/i.test(err.message)) {
        setError("Connector access changed elsewhere. Reopen this bot to review its permissions.");
      } else if (err instanceof Error && /already exists/i.test(err.message)) {
        setError("A bot already has this name. Choose a different name.");
        nameField.current?.select();
      } else {
        const action = confirming ? bot?.builtin ? "reset" : "delete" : "save";
        setError(`Couldn’t ${action} this bot. Check your connection and try again.`);
      }
    } finally {
      setSaving(false);
    }
  }

  function cancel() {
    if (saving) return;
    if (confirming) {
      setConfirming(false);
      setError("");
    } else {
      onClose();
    }
  }

  return (
    <dialog
      ref={dialog}
      className="bot-editor"
      aria-label={bot ? `Edit ${bot.name}` : "New bot"}
      data-testid="bot-editor-modal"
      onCancel={(event) => { event.preventDefault(); cancel(); }}
      onClick={(event) => { if (event.target === event.currentTarget) cancel(); }}
    >
      <form onSubmit={submit}>
        <header>
          <h2>{bot ? "Edit bot" : "New bot"}</h2>
          <button type="button" className="icon" aria-label="Close" disabled={saving} onClick={onClose}>
            <X size={18} aria-hidden />
          </button>
        </header>

        <div className="bot-editor-body" hidden={confirming}>
          <label>
            Name
            <input
              ref={nameField}
              value={name}
              onChange={(event) => update({ name: event.target.value })}
              placeholder="Name your bot"
              maxLength={60}
              required={!confirming}
              aria-invalid={duplicate}
              aria-describedby={duplicate ? "bot-name-error" : undefined}
              data-testid="bot-name-input"
            />
          </label>
          {duplicate && <p id="bot-name-error" role="alert">A bot already has this name. Choose a different name.</p>}
          {avatars.length > 0 && (
            <div className="portrait-picker" role="group" aria-label="Bot appearance">
              <span>Avatar</span>
              <div>
                {avatars.map(preset => (
                  <button
                    type="button"
                    key={preset.id}
                    title={preset.label}
                    aria-label={preset.label}
                    aria-pressed={(patch.model_3d ?? bot?.model_3d ?? "lumi") === preset.model_3d}
                    onClick={() => update({
                      avatar: preset.path,
                      model_3d: preset.model_3d,
                      colors: preset.default_colors,
                    })}
                  >
                    <BotAvatar flat model3d={preset.model_3d} name={preset.label} size={30} colors={preset.default_colors} />
                  </button>
                ))}
              </div>
            </div>
          )}
          <label>
            Instructions
            <textarea
              rows={4}
              value={instructions}
              onChange={(event) => update({ instructions: event.target.value })}
              placeholder="What should this bot do? How should it respond?"
              maxLength={4000}
              data-testid="bot-instructions-input"
            />
          </label>

          <details open={focusWelcome}>
            <summary><ChevronRight size={15} aria-hidden /> Welcome screen</summary>
            <label>
              Greeting
              <input maxLength={240} value={patch.greeting ?? bot?.greeting ?? ""}
                placeholder="How can I help?" onChange={event => update({ greeting: event.target.value })} />
            </label>
            <label>
              Suggested prompts
              <textarea ref={promptField} rows={5} value={prompts} aria-describedby="bot-prompts-help"
                onChange={event => {
                  const value = event.target.value;
                  setPrompts(value);
                  const lines = value.split("\n").map(line => line.trim()).filter(Boolean);
                  event.target.setCustomValidity(lines.length > 6 || lines.some(line => [...line].length > 240)
                    ? "Use up to six prompts of 240 characters each." : "");
                  update({ starters: lines });
                }} />
            </label>
            <p className="muted small" id="bot-prompts-help">One per line, up to six. Leave blank for suggestions based on this bot’s role and access.</p>
          </details>

          <details onToggle={(event) => setShowAccess(event.currentTarget.open)}>
            <summary>
              <ChevronRight size={15} aria-hidden /> Access
              <span>
                {enabled.length} {enabled.length === 1 ? "capability" : "capabilities"} · {allConnectors
                  ? "All connectors" : `${connectors.length} ${connectors.length === 1 ? "connector" : "connectors"}`}
              </span>
            </summary>
            <fieldset>
              <legend>Capabilities</legend>
              {capabilities.length === 0 && <p>Capability settings are unavailable. Existing access is unchanged.</p>}
              {capabilities.map((cap) => (
                <label className="bot-editor-check" key={cap.id} title={cap.desc}>
                  <input
                    type="checkbox"
                    checked={enabled.includes(cap.id)}
                    onChange={() => update({ capabilities: toggle(enabled, cap.id) })}
                  />
                  {cap.label}
                </label>
              ))}
            </fieldset>
            <fieldset>
              <legend>Connectors</legend>
              {bot?.custom_mcps?.includes("*") && (
                <label className="bot-editor-check">
                  <input
                    type="checkbox"
                    checked={allConnectors}
                    onChange={() => update({ custom_mcps: allConnectors ? [] : bot.custom_mcps })}
                  />
                  All current and future connectors
                </label>
              )}
              {servers.isLoading && <p role="status">Loading connectors…</p>}
              {servers.error && (
                <p role="alert">
                  Couldn’t load connectors.{" "}
                  <button className="ghost" type="button" onClick={() => void servers.refetch()}>Retry</button>
                </p>
              )}
              {servers.data && !connectorNames.length && !allConnectors && <p>No connectors configured.</p>}
              {connectorNames.map((id) => (
                <label className="bot-editor-check" key={id}>
                  <input
                    type="checkbox"
                    checked={allConnectors || connectors.includes(id)}
                    disabled={allConnectors || (!connectors.includes(id) && connectors.length >= 24)}
                    onChange={() => update({ custom_mcps: toggle(connectors, id) })}
                  />
                  {id}
                </label>
              ))}
            </fieldset>
          </details>

          <details>
            <summary><ChevronRight size={15} aria-hidden /> Model and voice</summary>
            <div className="bot-editor-options">
              <label>
                Provider
                <select
                  value={harness}
                  onChange={(event) => {
                    const id = event.target.value;
                    update({ harness: id, model: "" });
                    if (id) void refreshProvider(id).catch(() => undefined);
                  }}
                >
                  <option value="">Use default</option>
                  {harness && !provider && <option value={harness}>{harness}</option>}
                  {installed.map((p) => <option key={p.id} value={p.id}>{p.name}</option>)}
                </select>
              </label>
              <label>
                Model
                <select value={model} disabled={!harness} onChange={(event) => update({ model: event.target.value })}>
                  <option value="">Provider default</option>
                  {model && !provider?.models.some((m) => m.id === model) && <option value={model}>{model}</option>}
                  {provider?.models.map((m) => <option key={m.id} value={m.id}>{m.name || m.id}</option>)}
                </select>
              </label>
              <label>
                Voice preset
                <select value={voice} onChange={(event) => update({ voice: event.target.value })}>
                  <option value="">Browser default</option>
                  {voice && !voices.includes(voice) && <option value={voice}>{voice}</option>}
                  {voices.map((id) => <option key={id} value={id}>{id[0]!.toUpperCase() + id.slice(1)}</option>)}
                </select>
              </label>
              <label className="bot-editor-check">
                <input
                  type="checkbox"
                  checked={autoSpeak}
                  onChange={(event) => update({ auto_speak: event.target.checked })}
                />
                Auto-speak replies
              </label>
            </div>
          </details>
        </div>

        {confirming && bot && (
          <p className="bot-editor-confirm" role="alert">
            {bot.builtin
              ? "Reset to Taskmaster defaults? This replaces your changes and enables every capability and connector."
              : `Delete ${bot.name}? This can’t be undone.`}
          </p>
        )}
        {error && <p className="bot-editor-error" role="alert">{error}</p>}
        <footer>
          {bot && !confirming && (
            <button
              type="button"
              className="ghost bot-editor-remove"
              disabled={saving}
              onClick={() => { setError(""); setConfirming(true); }}
            >
              {bot.builtin ? "Reset" : "Delete"}
            </button>
          )}
          <button type="button" className="ghost" onClick={cancel} disabled={saving}>Cancel</button>
          <button
            type="submit"
            className="primary"
            disabled={saving || (!confirming && (!name.trim() || duplicate))}
            data-testid="bot-save-btn"
          >
            {saving ? "Saving…" : confirming ? (bot?.builtin ? "Reset bot" : "Delete bot") : bot ? "Save" : "Create bot"}
          </button>
        </footer>
      </form>
    </dialog>
  );
}
