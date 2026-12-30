import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api, type ComputerSettings, type VoiceStatusView } from "../../api";
import { setTalkShortcut, talkShortcut, type TalkShortcut } from "../../desktop";
import { setPrefs, usePrefs } from "../../prefs";
import { store, useStore } from "../store/clientStore";
import {
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  SettingSwitch,
} from "./sectionShared";

type PauseBucket = "short" | "balanced" | "patient";

const PAUSE_MS: Record<PauseBucket, number> = {
  short: 350,
  balanced: 800,
  patient: 1300,
};

function pauseBucketOf(ms?: number): PauseBucket {
  if (!ms || ms <= 500) return "short";
  if (ms <= 1050) return "balanced";
  return "patient";
}

export function VoiceSection() {
  const bots = useStore((s) => s.bots);
  const prefs = usePrefs();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [settings, setSettings] = useState<ComputerSettings | null>(null);
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusView | null>(null);
  const [wakeDraft, setWakeDraft] = useState("");
  const [savingKey, setSavingKey] = useState<string | null>(null);
  const [installingVoice, setInstallingVoice] = useState(false);

  const [shortcut, setShortcut] = useState<TalkShortcut | null>(null);
  useEffect(() => {
    void talkShortcut().then(setShortcut);
  }, []);
  const toggleShortcut = async (enabled: boolean) => {
    setSavingKey("shortcut");
    setSaveError(null);
    try {
      setShortcut(await setTalkShortcut(enabled));
    } catch {
      setSaveError("The desktop didn’t take the shortcut. You can add one yourself in its keyboard settings.");
    } finally {
      setSavingKey(null);
    }
  };

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    setStatusError(null);

    // One batch of requests per open section (no background polling).
    const [compRes, statusRes] = await Promise.allSettled([
      api.computerSettings(),
      api.voiceStatus(),
    ]);

    if (compRes.status === "rejected" && statusRes.status === "rejected") {
      setError("Couldn’t load voice settings.");
      setLoading(false);
      return;
    }

    if (compRes.status === "fulfilled") {
      setSettings(compRes.value);
      setWakeDraft(compRes.value.voice_wake_word ?? "");
    } else {
      setError("Couldn’t load saved voice preferences.");
    }

    if (statusRes.status === "fulfilled") {
      setVoiceStatus(statusRes.value);
    } else {
      setStatusError("Couldn’t check offline voice support on this computer.");
    }

    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // One small question every 2 s, only while an install runs, this page is open, and the tab is visible.
  const installState = voiceStatus?.install?.state;
  useEffect(() => {
    if (installState !== "installing") return;
    let timer: number | null = null;
    const poll = () => {
      void api.voiceStatus().then(setVoiceStatus).catch(() => {});
    };
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      if (timer === null) timer = window.setInterval(poll, 2000);
    };
    const onVis = () => {
      sync();
      if (!document.hidden) poll();
    };
    sync();
    document.addEventListener("visibilitychange", onVis);
    return () => {
      document.removeEventListener("visibilitychange", onVis);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [installState]);

  const patchSettings = async (key: string, patch: Partial<ComputerSettings>, successNote?: string) => {
    if (!settings) return;
    const previous = settings;
    const next: ComputerSettings = { ...settings, ...patch };
    setSettings(next);
    setSavingKey(key);
    setSaveError(null);
    try {
      const saved = await api.updateComputerSettings(next);
      setSettings(saved);
      if (patch.voice_wake_word !== undefined) {
        setWakeDraft(saved.voice_wake_word ?? "");
      }
      if (successNote) store.pushNotice(successNote);
    } catch {
      setSettings(previous);
      setSaveError("Couldn’t save that voice setting. Try again.");
    } finally {
      setSavingKey(null);
    }
  };

  const saveWakeWord = async (e: FormEvent) => {
    e.preventDefault();
    const cleaned = wakeDraft.trim();
    await patchSettings(
      "wake",
      { voice_wake_word: cleaned },
      cleaned ? `Wake word set to “${cleaned}”.` : "Wake word turned off.",
    );
  };

  const toggleBotAutoSpeak = async (botId: string, botName: string, next: boolean) => {
    setSavingKey(`bot:${botId}`);
    setSaveError(null);
    try {
      await api.updateBot(botId, { auto_speak: next });
      await store.refreshBots();
      store.pushNotice(next ? `${botName} will read replies aloud.` : `${botName} won’t read replies aloud.`);
    } catch {
      setSaveError(`Couldn’t update spoken replies for ${botName}. Try again.`);
    } finally {
      setSavingKey(null);
    }
  };

  const installOfflineVoice = async () => {
    setInstallingVoice(true);
    setSaveError(null);
    try {
      const res = await api.installLocalVoice();
      setVoiceStatus((prev) => (prev ? { ...prev, install: res } : prev));
      store.pushNotice("Started installing offline voice on this computer.");
    } catch {
      setSaveError("Couldn’t start installing offline voice. Try again.");
    } finally {
      setInstallingVoice(false);
    }
  };

  if (loading) {
    return <SectionLoading label="Checking voice settings…" />;
  }

  if (error && !settings && !voiceStatus) {
    return <SectionError message={error} onRetry={() => void load()} />;
  }

  const savedWake = (settings?.voice_wake_word ?? "").trim();
  const wakeChanged = wakeDraft.trim() !== savedWake;
  const pauseBucket = pauseBucketOf(settings?.voice_endpoint_ms);
  const installing = voiceStatus?.install?.state === "installing";
  const upgrade = Boolean(voiceStatus?.ready && voiceStatus.stt_upgrade);
  const offlineState = installing
    ? voiceStatus?.install?.message || "Installing on this computer…"
    : voiceStatus?.ready
      ? upgrade
        ? "Ready. Cohere Transcribe 2 Nano is faster and makes about half as many mistakes. It is a 528 MB download."
        : voiceStatus.stt_engine === "cohere-transcribe"
          ? "Ready on this computer, with Cohere Transcribe 2 Nano"
          : "Ready on this computer"
      : "Not installed yet, so browser dictation is used instead";
  const spokenEngineLabel =
    voiceStatus?.tts_engine || voiceStatus?.tts ? "On-device voice ready" : "Browser voice";
  const noLocalVoice = Boolean(
    voiceStatus &&
      !voiceStatus.ready &&
      !voiceStatus.tts &&
      !voiceStatus.tts_engine &&
      voiceStatus.install?.state !== "installing",
  );

  return (
    <div className="tm-settings-section-body" data-testid="settings-voice">
      {error && <SectionError message={error} onRetry={() => void load()} />}
      {statusError && <SectionError message={statusError} onRetry={() => void load()} />}
      {saveError && <SectionError message={saveError} />}

      {noLocalVoice && (
        <SectionEmpty
          title="Offline voice isn’t installed yet."
          detail="Browser dictation and browser speech still work, or you can install offline voice below."
        />
      )}

      {shortcut && (
        <SettingSubsection title="Talk" description="Say something to your bots while you are in another app.">
          <div className="tm-setting-group">
            <div className="tm-setting-row is-switch-row">
              <div className="tm-setting-copy">
                <div className="tm-setting-label">Talk from anywhere</div>
                <p className="tm-setting-desc">
                  Press <kbd className="tm-kbd">{shortcut.keys}</kbd> in any app to talk with the bot you last had open, and again to stop.
                  This adds a shortcut to your desktop’s keyboard settings, where you can pick other keys.
                </p>
              </div>
              <SettingSwitch
                checked={shortcut.enabled}
                disabled={savingKey !== null}
                label="Talk from anywhere"
                onChange={(next) => void toggleShortcut(next)}
                testId="voice-shortcut-switch"
              />
            </div>
          </div>
        </SettingSubsection>
      )}

      <SettingSubsection
        title="Dictation"
        description="Speak into the microphone instead of typing."
      >
        <div className="tm-setting-group">
          {voiceStatus && (
            <div className="tm-setting-row" data-testid="voice-offline-status">
              <div className="tm-setting-copy">
                <div className="tm-setting-label">Offline speech recognition</div>
                <p className="tm-setting-desc">
                  <span className={`tm-setting-status ${voiceStatus.ready ? "is-ok" : ""}`}>
                    {offlineState}
                  </span>
                </p>
              </div>
              {(!voiceStatus.ready || upgrade) && !installing && (
                <button
                  type="button"
                  className="tm-btn-subtle"
                  disabled={installingVoice}
                  onClick={() => void installOfflineVoice()}
                  data-testid="voice-install-btn"
                >
                  {installingVoice ? "Starting…" : upgrade ? "Get it" : "Install offline voice"}
                </button>
              )}
            </div>
          )}

          {settings && (
            <>
              <div className="tm-setting-row is-switch-row">
                <div className="tm-setting-copy">
                  <div className="tm-setting-label">Cloud dictation backup</div>
                  <p className="tm-setting-desc">
                    Use a configured online voice service only when offline dictation isn’t available.
                  </p>
                </div>
                <SettingSwitch
                  checked={settings.voice_cloud_fallback !== false}
                  disabled={savingKey !== null}
                  label="Cloud dictation backup"
                  onChange={(next) => void patchSettings("cloud", { voice_cloud_fallback: next })}
                  testId="voice-cloud-switch"
                />
              </div>

              <div className="tm-setting-row">
                <div className="tm-setting-copy">
                  <div className="tm-setting-label">Pause before sending speech</div>
                  <p className="tm-setting-desc">How long to wait after you stop speaking before finishing a turn.</p>
                </div>
                <div className="tm-segmented" role="radiogroup" aria-label="Pause before sending speech">
                  {(["short", "balanced", "patient"] as PauseBucket[]).map((bucket) => (
                    <button
                      key={bucket}
                      type="button"
                      role="radio"
                      aria-checked={pauseBucket === bucket}
                      disabled={savingKey !== null}
                      className={`tm-seg-btn ${pauseBucket === bucket ? "is-on" : ""}`}
                      onClick={() => void patchSettings("pause", { voice_endpoint_ms: PAUSE_MS[bucket] })}
                    >
                      {bucket === "short" ? "Short" : bucket === "balanced" ? "Balanced" : "Patient"}
                    </button>
                  ))}
                </div>
              </div>

              <div className="tm-setting-row is-switch-row">
                <div className="tm-setting-copy">
                  <div className="tm-setting-label">Send drafts by voice</div>
                  <p className="tm-setting-desc">
                    Off by default so sending needs a tap. When on, hold to speak, hear the read-back, and say “send it now”.
                  </p>
                </div>
                <SettingSwitch
                  checked={Boolean(settings.voice_send_enabled)}
                  disabled={savingKey !== null}
                  label="Send drafts by voice"
                  onChange={(next) => void patchSettings("send", { voice_send_enabled: next })}
                  testId="voice-send-switch"
                />
              </div>
            </>
          )}
        </div>
      </SettingSubsection>

      <SettingSubsection
        title="Spoken replies"
        description="Control when bots speak aloud or play quiet chimes in this browser."
      >
        <div className="tm-setting-group">
          {voiceStatus && (
            <div className="tm-setting-row">
              <div className="tm-setting-copy">
                <div className="tm-setting-label">Read-aloud voice</div>
                <p className="tm-setting-desc">{spokenEngineLabel}</p>
              </div>
            </div>
          )}

          {settings && (
            <div className="tm-setting-row is-switch-row">
              <div className="tm-setting-copy">
                <div className="tm-setting-label">Speak progress updates while working</div>
                <p className="tm-setting-desc">Announce major checkpoints aloud during background work.</p>
              </div>
              <SettingSwitch
                checked={Boolean(settings.voice_milestone_narration)}
                disabled={savingKey !== null}
                label="Speak progress updates while working"
                onChange={(next) => void patchSettings("milestones", { voice_milestone_narration: next })}
                testId="voice-milestones-switch"
              />
            </div>
          )}

          {/* Frequency x cardinality: rendered once for B bots (typically <= 10); toggles update 1 bot. */}
          {bots.map((bot) => (
            <div key={bot.id} className="tm-setting-row is-switch-row" data-testid={`voice-bot-speak-${bot.id}`}>
              <div className="tm-setting-copy">
                <div className="tm-setting-label">Read {bot.name}’s replies aloud</div>
                <p className="tm-setting-desc">Automatically speak finished replies from {bot.name}.</p>
              </div>
              <SettingSwitch
                checked={Boolean(bot.auto_speak)}
                disabled={savingKey !== null}
                label={`Read ${bot.name}'s replies aloud`}
                onChange={(next) => void toggleBotAutoSpeak(bot.id, bot.name, next)}
              />
            </div>
          ))}

          <div className="tm-setting-row is-switch-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Chime when work finishes</div>
              <p className="tm-setting-desc">Play a quiet browser sound when a task completes.</p>
            </div>
            <SettingSwitch
              checked={prefs.sound}
              label="Chime when work finishes"
              onChange={(sound) => setPrefs({ sound })}
              testId="voice-sound-switch"
            />
          </div>

          <div className="tm-setting-row is-switch-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Chime when a bot needs you</div>
              <p className="tm-setting-desc">Play a quiet sound when an approval or question is waiting.</p>
            </div>
            <SettingSwitch
              checked={prefs.attentionSound}
              label="Chime when a bot needs you"
              onChange={(attentionSound) => setPrefs({ attentionSound })}
              testId="voice-attention-switch"
            />
          </div>
        </div>
      </SettingSubsection>

      {settings && (
        <SettingSubsection
          title="Wake word"
          description="Used during hands-free listening. Leave blank to turn wake word off."
        >
          <form className="tm-settings-form-row" onSubmit={(e) => void saveWakeWord(e)} data-testid="voice-wake-form">
            <label className="tm-settings-field" htmlFor="tm-voice-wake">
              <span>Wake phrase</span>
              <input
                id="tm-voice-wake"
                type="text"
                className="tm-input"
                placeholder="e.g. Hey Taskmaster"
                value={wakeDraft}
                onChange={(e) => setWakeDraft(e.target.value)}
                disabled={savingKey !== null}
                data-testid="voice-wake-input"
              />
            </label>
            <button
              type="submit"
              className="tm-btn-accent"
              disabled={savingKey !== null || !wakeChanged}
              data-testid="voice-wake-save"
            >
              {savingKey === "wake" ? "Saving…" : "Save"}
            </button>
            {savedWake && (
              <button
                type="button"
                className="tm-btn-text"
                disabled={savingKey !== null}
                onClick={() => void patchSettings("wake", { voice_wake_word: "" }, "Wake word turned off.")}
                data-testid="voice-wake-clear"
              >
                Clear
              </button>
            )}
          </form>
        </SettingSubsection>
      )}
    </div>
  );
}
