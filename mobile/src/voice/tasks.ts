import type { TaskmasterClient } from "../transport/client";
import type { ComputerSessionSummary as Session } from "../types";

type Client = Pick<
  TaskmasterClient,
  | "listT3Threads"
  | "listComputerSessions"
  | "listBots"
  | "startComputerSession"
  | "getComputerSession"
  | "cancelComputerSession"
  | "steerComputerSession"
  | "talkComputerSession"
>;
type Proposal = {
  kind: "start" | "cancel" | "steer";
  task: string;
  bot: string;
  name: string;
  parent?: string;
  expires: number;
};
const main = "taskmaster-pa";
const terminal = (s: Session) =>
  ["done", "failed", "cancelled"].includes(s.status);
const clean = (text: string) => text.replace(/\s+/g, " ").trim();
const short = (text: string) => clean(text).slice(0, 650);

export function taskReport(s: Session) {
  if (s.status === "done")
    return (
      "Task finished. " +
      (s.final_reply
        ? short(s.final_reply)
        : "No reply was returned. Check History for details.")
    );
  if (s.status === "failed")
    return (
      "Task failed. " +
      short(s.error || s.final_reply || "Check History for details.")
    );
  if (s.status === "cancelled") return "Task cancelled.";
  if (s.handoff || s.status === "needs_human")
    return (
      "Needs your input. " +
      short(s.handoff?.reason || "Open Inbox to continue.")
    );
  if (s.status === "paused") return "Task paused. Open History to review it.";
  return s.status === "running"
    ? short(s.job?.status_line || "Still working on " + s.task)
    : "Task status is " + s.status;
}

/** Only explicit user turns enter this router. Model replies are display-only. */
export class VoiceTasks {
  pending?: Proposal;
  session?: Session;
  busy = false;
  private version = 0;
  private polling = false;
  private failures = 0;
  private next = 0;
  private who?: { id: string; name: string };

  /** With a bot, requests go to it. With its running work, talk is about that from the start. */
  constructor(who?: { id: string; name: string }, working?: Session) {
    this.who = who;
    if (working) this.session = { ...working, bot_id: working.bot_id || who?.id, bot_name: working.bot_name || who?.name };
  }

  discard() {
    this.version++;
    this.pending = undefined;
  }

  async turn(client: Client, raw: string): Promise<string | undefined> {
    const text = raw
      .trim()
      .replace(/[.!?]+$/, "")
      .replace(/^(?:(?:can|could|would) you |please )+/i, "");
    if (this.busy)
      return "Waiting for your computer. I haven't sent another request.";
    const proposal = this.pending;
    const confirm =
      /^(yes|confirm|go ahead|do it|send it|yes please|yes do it|yes go ahead)$/i.test(
        text,
      );
    if (
      proposal &&
      /^(no|never mind|nevermind|cancel|discard|no thanks)$/i.test(text)
    ) {
      this.discard();
      return "Discarded. Nothing was sent.";
    }
    if (confirm) {
      this.discard();
      if (!proposal || proposal.expires < Date.now())
        return "No pending request. Please say the task again.";
      this.busy = true;
      try {
        if (proposal.kind === "cancel") {
          const result = await client.cancelComputerSession(proposal.parent!, {
            singleAttempt: true,
          });
          return result.ok
            ? "Cancellation requested. I'll check the result."
            : "Cancellation was not accepted.";
        }
        if (proposal.kind === "steer") {
          const result = await client.steerComputerSession(
            proposal.parent!,
            proposal.task,
            { singleAttempt: true },
          );
          return "Your computer reported " + result.outcome + ".";
        }
        const job = await client.startComputerSession(
          {
            task: proposal.task,
            bot_id: proposal.bot,
            parent_session_id: proposal.parent,
          },
          { singleAttempt: true },
        );
        if (!job?.id || !job.status) throw Error("Missing task receipt");
        this.session = {
          ...job,
          bot_id: job.bot_id || proposal.bot,
          bot_name: job.bot_name || proposal.name,
        };
        this.next = Date.now() + 3000;
        this.failures = 0;
        return job.status === "running" && !job.handoff
          ? proposal.name + " started. I'll check for a result."
          : taskReport(job);
      } catch {
        return "I couldn't verify that request. Check History before trying again.";
      } finally {
        this.busy = false;
      }
    }
    if (/^(stop|pause|quiet|stop talking)$/i.test(text)) return undefined;
    this.discard();
    const version = this.version;
    const current = this.session;
    if (
      /^(?:list|show|read|check|what are) (?:my )?(?:recent )?t[ -]?(?:3|three)(?: code)? (?:threads|tasks|runs)$/i.test(
        text,
      )
    ) {
      const threads = await client.listT3Threads({ limit: 5 });
      return threads.length
        ? threads
            .slice(0, 5)
            .map((t) => short(t.title).slice(0, 90) + ". " + t.status)
            .join(". ")
        : "No recent T3 Code threads.";
    }
    if (
      /^(?:list|show|read|which are|what are) (?:my |the )?(?:available )?bots$/i.test(
        text,
      )
    ) {
      const bots = await client.listBots();
      return bots.length
        ? "You can ask " + bots.map((b) => b.name).join(", ") + "."
        : "No bots found.";
    }
    if (
      /^(?:what(?:'s| is) running|(?:list|show|read) (?:my )?(?:running|active) tasks)$/i.test(
        text,
      )
    ) {
      const sessions = await client.listComputerSessions();
      const active = sessions.filter((s) => !terminal(s));
      return active.length
        ? active
            .slice(0, 5)
            .map(
              (s) =>
                (s.bot_name || "Taskmaster") +
                ". " +
                short(s.task).slice(0, 100) +
                ". " +
                s.status.replaceAll("_", " "),
            )
            .join(". ")
        : "No active bot tasks.";
    }
    if (
      /^(task status|status|what(?:'s| is) (?:the |my )?(?:task )?(?:status|progress)|how(?:'s| is) it going|(?:read|repeat)(?: the)? result|is it done)$/i.test(
        text,
      )
    ) {
      if (!current)
        return "No task in this conversation. Say start a task, then describe it.";
      const result = await client.getComputerSession(current.id);
      if (version !== this.version || result.id !== current.id) return "";
      this.session = {
        ...result,
        bot_id: result.bot_id || current.bot_id,
        bot_name: result.bot_name || current.bot_name,
      };
      return taskReport(result);
    }
    if (/^(?:start|create|run|do) (?:a )?task$/i.test(text))
      return "Say start a task followed by what you want me to do.";
    const cancel = /^(stop|cancel) (?:the |my |that |current )*task$/i.test(
      text,
    );
    const follow =
      /^(?:follow up(?: with)?|tell (?:it|them) to|also)[:,]?\s+(.+)$/i.exec(
        text,
      );
    const named = /^(?:ask|tell|have) (.{1,60}?) to (.+)$/i.exec(text);
    const start =
      /^(?:start|create|run|do|new)(?: a| the| this)? task(?: to)?[,:]?\s+(.+)$/i.exec(
        text,
      );
    const actionable =
      /^(?:audit|plan|design|update|create|open|translate|explain the code|check|review|research|summarize|investigate|fix|draft|build|implement|write|find|run|test|analyze|analyse|compare|prepare|debug|organize|search)\s+.+/i.test(
        text,
      );
    const working = current?.status === "running" && !current.handoff;
    const loose = !cancel && !follow && !named && !start;
    if (loose && !actionable && !working) return undefined;
    if (
      /\b(password|passcode|otp|api key|access token|secret key)\b/i.test(text)
    )
      return "Keep credentials out of voice requests.";
    // The computer tells talk, a change and something for later apart, and answers at once.
    if (loose && working && text.length <= 2000) {
      this.busy = true;
      try {
        const { say } = await client.talkComputerSession(current.id, text);
        return version === this.version ? say : "";
      } catch (e) {
        const why = e instanceof Error ? e.message : "";
        if (/unknown remote command|\(404\)/i.test(why)) return actionable ? "A task is active. Say follow up, task status, or cancel the task." : undefined;
        if (/isn.t running/i.test(why)) return "That has just finished. Ask me for the task status.";
        return "I couldn't check that with your computer. Try again in a moment.";
      } finally {
        this.busy = false;
      }
    }
    if ((cancel || follow) && !current)
      return "There isn't a task in this conversation yet.";
    if (cancel && current && terminal(current)) return taskReport(current);
    if (current && !terminal(current) && !cancel && !follow)
      return "A task is active. Say follow up, task status, or cancel the task.";
    const task = (
      cancel ? current!.task : follow?.[1] || named?.[2] || start?.[1] || text
    ).trim();
    if (task.length > 500)
      return "Please shorten the request to under 500 characters for review.";
    let bot = current?.bot_id || this.who?.id || main;
    let name = current?.bot_name || this.who?.name || "Taskmaster";
    if (!cancel && !follow) {
      const bots = await client.listBots();
      if (version !== this.version) return "";
      const target = named?.[1]?.toLowerCase();
      const matches = bots.filter((b) =>
        target ? b.name.toLowerCase() === target : b.id === (this.who?.id ?? main),
      );
      if (matches.length !== 1)
        return "I couldn't identify one bot. Say ask, the exact bot name, then what to do.";
      bot = matches[0]!.id;
      name = matches[0]!.name;
    }
    const kind = cancel
      ? "cancel"
      : follow && current?.status === "running"
        ? "steer"
        : "start";
    if (follow && current && !terminal(current) && kind !== "steer")
      return taskReport(current);
    this.pending = {
      kind,
      task,
      bot,
      name,
      parent: cancel || follow ? current?.id : undefined,
      expires: Date.now() + 60000,
    };
    return (
      (cancel ? "Cancel " : "Send to " + name + ". ") +
      task +
      "? Say confirm or discard."
    );
  }

  // One tracked session × at most one read every four seconds. Back off on failures.
  async poll(client: Client): Promise<string | undefined> {
    const s = this.session;
    if (
      !s ||
      terminal(s) ||
      this.busy ||
      this.polling ||
      Date.now() < this.next
    )
      return;
    this.polling = true;
    try {
      const latest = await client.getComputerSession(s.id);
      if (this.session !== s || latest.id !== s.id) return;
      this.failures = 0;
      this.session = {
        ...latest,
        bot_id: latest.bot_id || s.bot_id,
        bot_name: latest.bot_name || s.bot_name,
      };
      if (terminal(latest)) this.discard();
      if (latest.status !== s.status || latest.handoff?.id !== s.handoff?.id)
        return taskReport(latest);
    } catch {
      if (++this.failures === 2)
        return "I lost the task update. I'll keep checking. You can also open History.";
    } finally {
      this.polling = false;
      this.next =
        Date.now() +
        (this.failures
          ? Math.min(30000, 4000 * 2 ** Math.min(3, this.failures))
          : 4000);
    }
  }
}
