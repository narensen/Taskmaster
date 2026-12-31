import type {
  AvatarPreset,
  Bot,
  BotCapabilityMeta,
  BotCard,
  BotPage,
  ComputerCapabilities,
  ComputerRoutine,
  ComputerSession,
  ComputerSessionSummary,
} from "../../api";
import type { ComputerWait } from "./waitsApi";

export type { ComputerWait, WaitKind, WaitStatus } from "./waitsApi";

export type BotMoodState = "rest" | "working" | "waiting" | "stopped" | "asleep" | "listening" | "speaking";

export type BotShape = "chad" | "lumi" | "pip" | "nova" | "bolt" | "hex" | "rex" | "orb" | "milo" | "ink" | "cap" | "fin" | "dune";

export interface ScreenFrame {
  mime: string;
  data: string;
  info: string;
  hash?: string;
  /** The job it was seen in. A frame is never shown for another one. */
  sessionId?: string;
}

export interface StreamSlice {
  text: string;
  thought: string;
}

export type NeedItem =
  | {
      kind: "handoff";
      key: string;
      botId: string;
      sessionId: string;
      createdAt: number;
      handoff: NonNullable<ComputerSession["handoff"]>;
      session: ComputerSessionSummary;
      fullSession?: ComputerSession;
    }
  | {
      kind: "limit";
      key: string;
      botId: string;
      sessionId: string;
      createdAt: number;
      session: ComputerSessionSummary;
      fullSession?: ComputerSession;
    }
  | {
      kind: "card";
      key: string;
      botId: string;
      sessionId: string | null;
      createdAt: number;
      card: BotCard;
    };

export interface DayMark {
  id: string;
  side: "past" | "future";
  atMs: number;
  timeLabel: string;
  title: string;
  detail: string;
  status: "done" | "failed" | "stopped" | "scheduled";
  sessionId?: string;
  routineId?: string;
}

export interface StoreNotice {
  id: string;
  text: string;
  tone: "info" | "error";
  /** One thing to do about it, such as Undo. */
  act?: { label: string; run: () => void };
}

export interface QueuedMessage {
  id: string;
  botId: string;
  text: string;
  attachmentIds?: string[];
  createdAt: number;
  /** Why the daemon refused it. It waits for the person instead of being sent again. */
  failed?: string;
}

export interface StoreState {
  ready: boolean;
  loading: boolean;
  error: string | null;
  reconnecting: boolean;
  bots: Bot[];
  avatars: AvatarPreset[];
  capabilities: BotCapabilityMeta[];
  defaultBotId: string;
  sessions: ComputerSessionSummary[];
  sessionDetails: Record<string, ComputerSession>;
  loadedCountByBot: Record<string, number>;
  loadingOlderByBot: Record<string, boolean>;
  inboxCards: BotCard[];
  cardsByBot: Record<string, BotCard[]>;
  pagesByBot: Record<string, BotPage[]>;
  routines: ComputerRoutine[];
  waits: ComputerWait[];
  computerCaps: ComputerCapabilities | null;
  liveScreen: ScreenFrame | null;
  windowDismissedFor: Record<string, string>;
  windowForcedFor: Record<string, string>;
  takingOver: boolean;
  pendingPromptByBot: Record<string, string | null>;
  /** The files that go with it. */
  pendingFilesByBot: Record<string, string[] | undefined>;
  queuedMessages: QueuedMessage[];
  busyAction: Record<string, boolean>;
  notices: StoreNotice[];
}
