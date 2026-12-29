import { Select } from "../ui/Select";
import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { api, type UserMemory } from "../../api";
import { LongMemorySettings } from "../memory/LongMemory";
import { longMemory, type MemoryStatus } from "../memory/memoryApi";
import { store, useStore } from "../store/clientStore";
import {
  InlineConfirm,
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  listOf,
} from "./sectionShared";

const CATEGORY_ORDER = [
  "identity",
  "preference",
  "contact",
  "routine",
  "workflow",
  "fact",
] as const;

const CATEGORY_LABEL: Record<string, string> = {
  identity: "About you",
  preference: "Preferences",
  contact: "People and contacts",
  routine: "Habits and routines",
  workflow: "How you work",
  fact: "Other facts",
};

function categoryLabel(cat: string): string {
  const key = cat.trim().toLowerCase();
  if (CATEGORY_LABEL[key]) return CATEGORY_LABEL[key]!;
  return key ? key.charAt(0).toUpperCase() + key.slice(1) : "Other facts";
}
const CATEGORY_CHOICES = CATEGORY_ORDER.map((c) => ({ value: c, label: categoryLabel(c) }));

/** A lesson belongs to the bot that was corrected. */
const LESSON = "lesson:";
const taughtTo = (m: UserMemory) => (m.source.startsWith(LESSON) ? m.source.slice(LESSON.length) : null);

function snippetOf(text: string): string {
  const clean = text.trim().replace(/\s+/g, " ");
  return clean.length > 64 ? `${clean.slice(0, 61)}…` : clean;
}

function MemoryItem({
  memory,
  onUpdated,
  onDeleted,
}: {
  memory: UserMemory;
  onUpdated: (next: UserMemory) => void;
  onDeleted: (removed: UserMemory) => void;
}) {
  const [editing, setEditing] = useState(false);
  const botId = taughtTo(memory);
  const botName = useStore((s) => (botId ? s.bots.find((b) => b.id === botId)?.name ?? null : null));
  const [content, setContent] = useState(memory.content);
  const [category, setCategory] = useState(memory.category || "preference");
  const [pinned, setPinned] = useState(memory.pinned);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState<"save" | "delete" | null>(null);
  const [rowError, setRowError] = useState<string | null>(null);

  useEffect(() => {
    setContent(memory.content);
    setCategory(memory.category || "preference");
    setPinned(memory.pinned);
  }, [memory.content, memory.category, memory.pinned]);

  const saveEdit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = content.trim();
    if (!trimmed) return;
    setBusy("save");
    setRowError(null);
    try {
      const res = await api.saveMemory({
        id: memory.id,
        category,
        content: trimmed,
        pinned,
        importance: pinned ? 5 : memory.importance || 3,
      });
      onUpdated(res.memory);
      setEditing(false);
      store.pushNotice("Memory updated.");
    } catch {
      setRowError("Couldn’t save your edit. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const confirmDelete = async () => {
    setBusy("delete");
    setRowError(null);
    try {
      await api.deleteMemory(memory.id);
      setConfirming(false);
      onDeleted(memory);
    } catch {
      setRowError("Couldn’t forget this memory. Try again.");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="tm-setting-row-block" data-testid={`memory-row-${memory.id}`}>
      {editing ? (
        <form className="tm-settings-panel" onSubmit={(e) => void saveEdit(e)} data-testid={`memory-edit-form-${memory.id}`}>
          <label className="tm-settings-field" htmlFor={`mem-text-${memory.id}`}>
            <span>What should bots remember</span>
            <textarea
              id={`mem-text-${memory.id}`}
              className="tm-textarea"
              rows={3}
              value={content}
              onChange={(e) => setContent(e.target.value)}
              disabled={busy !== null}
            />
          </label>
          <div className="tm-settings-form-row">
            <label className="tm-settings-field" htmlFor={`mem-cat-${memory.id}`}>
              <span>Group</span>
              <Select
                id={`mem-cat-${memory.id}`}
                className="tm-select"
                value={category}
                onChange={setCategory}
                disabled={busy !== null}
                options={CATEGORY_CHOICES}
              />
            </label>
            <label className="tm-check-label">
              <input
                type="checkbox"
                checked={pinned}
                onChange={(e) => setPinned(e.target.checked)}
                disabled={busy !== null}
              />
              <span>Always keep in mind</span>
            </label>
          </div>
          <div className="tm-setting-actions">
            <button type="submit" className="tm-btn-accent" disabled={busy !== null || !content.trim()}>
              {busy === "save" ? "Saving…" : "Save"}
            </button>
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy !== null}
              onClick={() => {
                setContent(memory.content);
                setCategory(memory.category || "preference");
                setPinned(memory.pinned);
                setEditing(false);
              }}
            >
              Cancel
            </button>
          </div>
        </form>
      ) : (
        <div className="tm-setting-row-top">
          <div className="tm-setting-copy">
            <p className="tm-memory-content">{memory.content}</p>
            {botId ? (
              <p className="tm-setting-desc">{botName ? `${botName} learned this from you` : "Learned by a bot that is gone"}</p>
            ) : (
              memory.pinned && <p className="tm-setting-desc">Always kept in mind</p>
            )}
          </div>
          <div className="tm-setting-actions">
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy !== null}
              onClick={() => setEditing(true)}
              data-testid={`memory-edit-${memory.id}`}
            >
              Edit
            </button>
            <button
              type="button"
              className="tm-btn-text is-danger"
              disabled={busy !== null}
              onClick={() => setConfirming(true)}
              data-testid={`memory-delete-${memory.id}`}
            >
              Delete
            </button>
          </div>
        </div>
      )}

      {rowError && <SectionError message={rowError} />}

      {confirming && (
        <InlineConfirm
          prompt="Forget this memory?"
          confirmLabel="Confirm delete"
          busy={busy === "delete"}
          onConfirm={() => void confirmDelete()}
          onCancel={() => setConfirming(false)}
          testId={`memory-confirm-${memory.id}`}
        />
      )}
    </div>
  );
}

export function MemorySection() {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [memories, setMemories] = useState<UserMemory[]>([]);
  const [long, setLong] = useState<MemoryStatus | null>(null);
  const [query, setQuery] = useState("");
  const [newContent, setNewContent] = useState("");
  const [newCategory, setNewCategory] = useState<string>("preference");
  const [savingNew, setSavingNew] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);
  const [undoItem, setUndoItem] = useState<UserMemory | null>(null);
  const [undoBusy, setUndoBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      // One request per open section; filtering runs client-side with zero extra calls.
      // Both at once, so nothing moves under a hand that is already pressing something.
      const [list, long] = await Promise.all([api.memories(), longMemory.status().catch(() => null)]);
      setLong(long);
      setMemories(listOf(list));
    } catch {
      setError("Couldn’t load saved memory.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const addMemory = async (e: FormEvent) => {
    e.preventDefault();
    const content = newContent.trim();
    if (!content || savingNew) return;
    setSavingNew(true);
    setAddError(null);
    try {
      const res = await api.saveMemory({
        content,
        category: newCategory,
        pinned: true,
        importance: 5,
      });
      setMemories((prev) => [res.memory, ...prev.filter((m) => m.id !== res.memory.id)]);
      setNewContent("");
      store.pushNotice("Saved to memory.");
    } catch {
      setAddError("Couldn’t save that memory. Try again.");
    } finally {
      setSavingNew(false);
    }
  };

  const restoreDeleted = async () => {
    if (!undoItem || undoBusy) return;
    setUndoBusy(true);
    try {
      const res = await api.saveMemory({
        category: undoItem.category,
        content: undoItem.content,
        pinned: undoItem.pinned,
        importance: undoItem.importance,
        bot_id: taughtTo(undoItem) ?? undefined,
      });
      setMemories((prev) => [res.memory, ...prev]);
      setUndoItem(null);
      store.pushNotice("Memory restored.");
    } catch {
      store.pushNotice("Couldn’t restore that memory.", "error");
    } finally {
      setUndoBusy(false);
    }
  };

  // Frequency x cardinality: search keystrokes x M memories (typically M <= 200), linear pass.
  const grouped = useMemo(() => {
    const q = query.trim().toLowerCase();
    const filtered = q
      ? memories.filter(
          (m) =>
            m.content.toLowerCase().includes(q) ||
            categoryLabel(m.category).toLowerCase().includes(q),
        )
      : memories;

    const map = new Map<string, UserMemory[]>();
    for (const m of filtered) {
      const key = taughtTo(m) ? LESSON : (m.category || "fact").trim().toLowerCase();
      const bucket = map.get(key);
      if (bucket) bucket.push(m);
      else map.set(key, [m]);
    }

    const keys = [
      ...(map.has(LESSON) ? [LESSON] : []),
      ...CATEGORY_ORDER.filter((k) => map.has(k)),
      ...[...map.keys()].filter((k) => k !== LESSON && !CATEGORY_ORDER.includes(k as (typeof CATEGORY_ORDER)[number])),
    ];

    return keys.map((key) => ({
      key,
      label: key === LESSON ? "What you taught your bots" : categoryLabel(key),
      items: (map.get(key) ?? []).slice().sort((a, b) => Number(b.pinned) - Number(a.pinned)),
    }));
  }, [memories, query]);

  if (loading) {
    return <SectionLoading label="Loading what your bots remember…" />;
  }

  if (error) {
    return <SectionError message={error} onRetry={() => void load()} />;
  }

  return (
    <div className="tm-settings-section-body" data-testid="settings-memory">
      {long && <LongMemorySettings first={long} />}
      <SettingSubsection
        title="Add a memory"
        description="Save preferences, contacts, or context you want your bots to remember. Passwords and keys are blocked automatically."
      >
        <form className="tm-settings-form-row" onSubmit={(e) => void addMemory(e)} data-testid="memory-add-form">
          <label className="tm-settings-field" htmlFor="tm-memory-new">
            <span>Note to remember</span>
            <input
              id="tm-memory-new"
              type="text"
              className="tm-input"
              placeholder="e.g. I’m in Pacific time and prefer short replies"
              value={newContent}
              onChange={(e) => setNewContent(e.target.value)}
              disabled={savingNew}
              data-testid="memory-add-input"
            />
          </label>
          <label className="tm-settings-field tm-settings-field-compact" htmlFor="tm-memory-new-cat">
            <span>Group</span>
            <Select
              id="tm-memory-new-cat"
              className="tm-select"
              value={newCategory}
              onChange={setNewCategory}
              disabled={savingNew}
              options={CATEGORY_CHOICES}
            />
          </label>
          <button
            type="submit"
            className="tm-btn-accent"
            disabled={savingNew || !newContent.trim()}
            data-testid="memory-add-submit"
          >
            {savingNew ? "Saving…" : "Remember"}
          </button>
        </form>
        {addError && <SectionError message={addError} />}
      </SettingSubsection>

      {undoItem && (
        <div className="tm-settings-undo" role="status" data-testid="memory-undo-bar">
          <span>Forgot “{snippetOf(undoItem.content)}”.</span>
          <div className="tm-setting-actions">
            <button
              type="button"
              className="tm-btn-subtle"
              disabled={undoBusy}
              onClick={() => void restoreDeleted()}
              data-testid="memory-undo-btn"
            >
              {undoBusy ? "Restoring…" : "Undo"}
            </button>
            <button
              type="button"
              className="tm-btn-text"
              onClick={() => setUndoItem(null)}
            >
              Dismiss
            </button>
          </div>
        </div>
      )}

      <SettingSubsection
        title="Saved memory"
        description={
          memories.length === 0
            ? "Things you tell your bots to remember show up here."
            : `${memories.length} ${memories.length === 1 ? "item" : "items"} saved.`
        }
      >
        {memories.length > 0 && (
          <label className="tm-settings-field" htmlFor="tm-memory-search">
            <span className="sr-only">Search memory</span>
            <input
              id="tm-memory-search"
              type="search"
              className="tm-input"
              placeholder="Search what your bots remember…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              data-testid="memory-search-input"
            />
          </label>
        )}

        {memories.length === 0 ? (
          <SectionEmpty
            title="Nothing remembered yet."
            detail="Add a note above, or ask any bot in its room to remember something for you."
          />
        ) : grouped.length === 0 ? (
          <div className="tm-settings-empty" data-testid="memory-search-empty">
            <p>Nothing matches “{query}”.</p>
            <button type="button" className="tm-btn-text" onClick={() => setQuery("")}>
              Clear search
            </button>
          </div>
        ) : (
          <div className="tm-memory-groups" data-testid="memory-groups">
            {grouped.map((group) => (
              <div key={group.key} className="tm-settings-sub" data-testid={`memory-group-${group.key}`}>
                <h3 className="tm-memory-group-title">{group.label}</h3>
                <div className="tm-setting-group">
                  {group.items.map((item) => (
                    <MemoryItem
                      key={item.id}
                      memory={item}
                      onUpdated={(updated) =>
                        setMemories((prev) => prev.map((m) => (m.id === updated.id ? updated : m)))
                      }
                      onDeleted={(removed) => {
                        setMemories((prev) => prev.filter((m) => m.id !== removed.id));
                        setUndoItem(removed);
                      }}
                    />
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </SettingSubsection>
    </div>
  );
}
