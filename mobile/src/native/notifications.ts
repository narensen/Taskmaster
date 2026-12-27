import { runAction, runStatus } from "../runState";
import * as Notifications from "expo-notifications";
import { Platform } from "react-native";
import { chatOf } from "../handoff";
import type { ApprovalItem, RunSummary } from "../types";

export const CATEGORY_APPROVAL = "TM_APPROVAL";
export const CATEGORY_LIMIT = "TM_RUN_LIMIT";
export const ACTION_APPROVE = "TM_ACTION_APPROVE";
export const ACTION_DENY = "TM_ACTION_DENY";
export const ACTION_RESUME = "TM_ACTION_RESUME";
export const ACTION_CANCEL = "TM_ACTION_CANCEL";

const ONGOING_PROGRESS_PREFIX = "tm-live-progress-";

export interface LockScreenActionHandlers {
  onApprove: (approvalId: string) => Promise<void>;
  onDeny: (approvalId: string) => Promise<void>;
  onResumeRun: (runId: string) => Promise<void>;
  onCancelRun: (runId: string) => Promise<void>;
  onOpenRun?: (runId: string) => void;
  onOpenChat?: (chat: { bot: string; session?: string }) => void;
}

/**
 * Configure APNs / FCM notification categories so approvals and rate-limit pauses can be
 * acted on directly from the iOS/Android lock screen without opening the app.
 */
export async function registerActionableNotifications(requestPermission = true): Promise<boolean> {
  Notifications.setNotificationHandler({
    handleNotification: async () => ({
      shouldShowBanner: true,
      shouldShowList: true,
      shouldPlaySound: true,
      shouldSetBadge: true,
    }),
  });

  if (Platform.OS === "android") {
    await Notifications.setNotificationChannelAsync("bots", {
      name: "Bot notifications", importance: Notifications.AndroidImportance.HIGH,
    });
  }
  const existing = await Notifications.getPermissionsAsync();
  let status = existing.status;
  if (requestPermission && status !== "granted") {
    const req = await Notifications.requestPermissionsAsync();
    status = req.status;
  }

  await Notifications.setNotificationCategoryAsync(CATEGORY_APPROVAL, [
    {
      identifier: ACTION_APPROVE,
      buttonTitle: "Approve",
      options: { opensAppToForeground: false },
    },
    {
      identifier: ACTION_DENY,
      buttonTitle: "Deny",
      options: { opensAppToForeground: false, isDestructive: true },
    },
  ]);

  await Notifications.setNotificationCategoryAsync(CATEGORY_LIMIT, [
    {
      identifier: ACTION_RESUME,
      buttonTitle: "Retry Run",
      options: { opensAppToForeground: false },
    },
    {
      identifier: ACTION_CANCEL,
      buttonTitle: "Stop Run",
      options: { opensAppToForeground: false, isDestructive: true },
    },
  ]);

  return status === "granted";
}

export function attachNotificationActionListener(
  handlers: LockScreenActionHandlers
): () => void {
  const handled = (response: Notifications.NotificationResponse) => {
    const data = response.notification.request.content.data ?? {};
    const approvalId = typeof data.approvalId === "string" ? data.approvalId : "";
    const runId = typeof data.runId === "string" ? data.runId : "";
    const action = response.actionIdentifier;

    if (action === ACTION_APPROVE && approvalId) {
      void handlers.onApprove(approvalId);
    } else if (action === ACTION_DENY && approvalId) {
      void handlers.onDeny(approvalId);
    } else if (action === ACTION_RESUME && runId) {
      void handlers.onResumeRun(runId);
    } else if (action === ACTION_CANCEL && runId) {
      void handlers.onCancelRun(runId);
    } else if (action === Notifications.DEFAULT_ACTION_IDENTIFIER) {
      const chat = chatOf(data.path);
      if (runId) handlers.onOpenRun?.(runId);
      else if (chat) handlers.onOpenChat?.(chat);
    }
  };
  const sub = Notifications.addNotificationResponseReceivedListener(handled);
  // The tap that started the app came before anyone listened.
  void Notifications.getLastNotificationResponseAsync().then((last) => {
    if (!last || last.actionIdentifier !== Notifications.DEFAULT_ACTION_IDENTIFIER) return;
    void Notifications.clearLastNotificationResponseAsync().catch(() => {});
    handled(last);
  }).catch(() => {});
  return () => sub.remove();
}

export async function notifyApprovalNeeded(approval: ApprovalItem): Promise<void> {
  const detail =
    approval.command ||
    approval.paths?.[0] ||
    approval.reason ||
    "Tool call awaiting confirmation";
  await Notifications.scheduleNotificationAsync({
    identifier: `tm-approval-${approval.id}`,
    content: {
      title: `Approve ${approval.tool} · ${approval.run}`,
      body: detail.slice(0, 140),
      categoryIdentifier: CATEGORY_APPROVAL,
      data: { approvalId: approval.id, runId: approval.run },
      sound: true,
    },
    trigger: null,
  });
}

/**
 * Sync an active run's live status to an ongoing notification (Android foreground/sticky
 * progress bar & iOS Live Activity fallback payload). Dismisses automatically once idle.
 */
export async function syncRunProgressActivity(run: RunSummary): Promise<void> {
  const id = `${ONGOING_PROGRESS_PREFIX}${run.id}`;
  if (!run.active && !run.needs_you) {
    try {
      await Notifications.dismissNotificationAsync(id);
    } catch {
      // Ignore if already dismissed.
    }
    return;
  }

  const pages = run.pages ?? [];
  const passed = pages.filter((p) => p.state === "passed").length;
  const progressText =
    pages.length > 0 ? `${passed}/${pages.length} pages` : run.phase;
  const spend =
    typeof run.spent?.cost_usd === "number"
      ? ` · $${run.spent.cost_usd.toFixed(2)}`
      : "";

  await Notifications.scheduleNotificationAsync({
    identifier: id,
    content: {
      title: run.needs_you
        ? `Action Needed · ${run.id}`
        : `Taskmaster · ${run.id} (${progressText}${spend})`,
      body: runStatus(run),
      categoryIdentifier: runAction(run) === "retry" ? CATEGORY_LIMIT : undefined,
      data: { runId: run.id, platform: Platform.OS },
      sticky: Platform.OS === "android" && run.active,
      autoDismiss: !run.active,
      sound: run.needs_you,
    },
    trigger: null,
  });
}
