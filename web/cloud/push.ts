import type { TaskmasterClient } from "../../mobile/src/transport/client";

export async function togglePush(client: TaskmasterClient) {
  if (!window.isSecureContext || !("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
    throw new Error("Open Taskmaster over HTTPS. On iPhone, add it to the Home Screen and open it there.");
  }
  if (await Notification.requestPermission() !== "granted") {
    throw new Error("Allow notifications in your browser settings.");
  }
  await navigator.serviceWorker.register("/phone-sw.js");
  const { pushManager } = await navigator.serviceWorker.ready;
  const existing = await pushManager.getSubscription();
  if (existing && confirm("Turn off bot notifications in this browser?")) {
    await client.phonePush({ action: "web", enabled: false, subscription: serialize(existing) });
    await existing.unsubscribe();
    return "Bot notifications off";
  }
  if (existing) return "Bot notifications unchanged";
  const { key } = await client.phonePush({ action: "key" });
  if (!key) throw new Error("This computer does not support phone notifications yet.");
  const subscription = await pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  try {
    await client.phonePush({ action: "web", enabled: true, subscription: serialize(subscription) });
  } catch (error) {
    await subscription.unsubscribe();
    throw error;
  }
  return "Bot notifications on";
}

function serialize(sub: PushSubscription) {
  return { endpoint: sub.endpoint, ...sub.toJSON().keys, label: "Taskmaster Cloud" };
}
