self.addEventListener("push", event => {
  const { title, body, tag, url } = event.data.json();
  event.waitUntil(self.registration.showNotification(title, { body, tag, icon: "/icon.png", data: { url } }));
});

self.addEventListener("notificationclick", event => {
  event.notification.close();
  const open = new URLSearchParams((event.notification.data?.url ?? "").split("?")[1]);
  const chat = open.get("bot") && { bot: open.get("bot"), session: open.get("turn") ?? undefined };
  event.waitUntil((async () => {
    const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    const app = windows.find(client => new URL(client.url).pathname === "/");
    if (!app) return self.clients.openWindow(chat ? "/#open=" + encodeURIComponent(JSON.stringify(chat)) : "/");
    if (chat) app.postMessage({ open: chat });
    return app.focus();
  })());
});
