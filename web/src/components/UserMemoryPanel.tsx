import { useEffect, useState } from "react";
import { Bookmark, Pin, Trash2 } from "lucide-react";
import { api, type UserMemory } from "../api";
import { toast } from "../overlay";

const CATEGORIES = ["all", "identity", "preference", "contact", "routine", "workflow", "fact"] as const;

export function UserMemoryPanel() {
  const [memories, setMemories] = useState<UserMemory[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState<(typeof CATEGORIES)[number]>("all");
  const [newContent, setNewContent] = useState("");
  const [newCategory, setNewCategory] = useState<string>("preference");
  const [newPinned, setNewPinned] = useState(true);
  const [busy, setBusy] = useState(false);

  const load = async (q = query, cat = category) => {
    try {
      const list = await api.memories(cat === "all" ? undefined : cat, q.trim() || undefined);
      setMemories(list);
    } catch {
      // Ignore transient daemon poll error
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [category]);

  const onSave = async (e: React.FormEvent) => {
    e.preventDefault();
    const content = newContent.trim();
    if (!content) return;
    setBusy(true);
    try {
      await api.saveMemory({ content, category: newCategory, pinned: newPinned, importance: newPinned ? 5 : 3 });
      setNewContent("");
      await load();
      toast("Memory saved");
    } catch (err) {
      toast("Could not save memory", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const togglePin = async (m: UserMemory) => {
    try {
      await api.saveMemory({ id: m.id, category: m.category, content: m.content, pinned: !m.pinned });
      await load();
    } catch (err) {
      toast("Update failed", err instanceof Error ? err.message : String(err));
    }
  };

  const remove = async (id: string) => {
    try {
      await api.deleteMemory(id);
      await load();
      toast("Memory forgotten");
    } catch (err) {
      toast("Delete failed", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div data-testid="user-memory-panel" style={{ display: "grid", gap: 14 }}>
      <form onSubmit={onSave} style={{ display: "grid", gap: 8 }}>
        <div className="row wrap gap">
          <select
            value={newCategory}
            onChange={(e) => setNewCategory(e.target.value)}
            aria-label="Memory category"
          >
            <option value="preference">preference</option>
            <option value="identity">identity</option>
            <option value="contact">contact</option>
            <option value="routine">routine</option>
            <option value="workflow">workflow</option>
            <option value="fact">fact</option>
          </select>
          <input
            value={newContent}
            onChange={(e) => setNewContent(e.target.value)}
            placeholder="e.g. I work in IST (+05:30), prefer concise TypeScript examples, mom's email is…"
            style={{ flex: 1, minWidth: 260 }}
            data-testid="user-memory-input"
          />
          <label className="row gap small" style={{ cursor: "pointer" }}>
            <input type="checkbox" checked={newPinned} onChange={(e) => setNewPinned(e.target.checked)} />
            Pin
          </label>
          <button type="submit" className="primary small" disabled={busy || !newContent.trim()} data-testid="user-memory-save">
            {busy ? "Saving…" : "Remember"}
          </button>
        </div>
        <div className="small muted">
          Personal memory belongs strictly to you across projects and syncs to Supabase when connected. API keys and passwords are automatically blocked.
        </div>
      </form>

      <div className="row wrap gap between">
        <div className="row wrap gap">
          {CATEGORIES.map((c) => (
            <button
              key={c}
              type="button"
              className={category === c ? "primary small" : "ghost small"}
              onClick={() => setCategory(c)}
            >
              {c}
            </button>
          ))}
        </div>
        <div className="row gap">
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void load(query, category);
              }
            }}
            placeholder="Filter memories…"
            style={{ width: 200 }}
          />
          <button type="button" className="ghost small" onClick={() => void load(query, category)}>
            Search
          </button>
        </div>
      </div>

      {loading ? (
        <p className="small muted">Loading memories…</p>
      ) : memories.length === 0 ? (
        <div className="card" style={{ padding: 14 }}>
          <p className="small muted" style={{ margin: 0 }}>
            <Bookmark size={14} style={{ verticalAlign: "text-bottom", marginRight: 6 }} />
            No personal memories saved yet. Add one above or ask Taskmaster to remember preferences about you.
          </p>
        </div>
      ) : (
        <div style={{ display: "grid", gap: 8 }}>
          {memories.map((m) => (
            <div key={m.id} className="card row between wrap gap" style={{ padding: "10px 12px" }} data-testid={`memory-row-${m.id}`}>
              <div style={{ flex: 1, minWidth: 220 }}>
                <div className="row gap small" style={{ marginBottom: 4 }}>
                  <span className="pill small">{m.category}</span>
                  {m.pinned && <span className="pill small">pinned</span>}
                  <span className="muted small">source: {m.source}</span>
                </div>
                <div style={{ lineHeight: 1.45 }}>{m.content}</div>
              </div>
              <div className="row gap">
                <button
                  type="button"
                  className="ghost small"
                  title={m.pinned ? "Unpin" : "Pin"}
                  onClick={() => void togglePin(m)}
                >
                  <Pin size={13} aria-hidden />
                </button>
                <button
                  type="button"
                  className="ghost small"
                  title="Forget memory"
                  onClick={() => void remove(m.id)}
                  data-testid={`memory-delete-${m.id}`}
                >
                  <Trash2 size={13} aria-hidden />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
