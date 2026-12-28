/** The privacy policy, once: the app shows it, and `scripts/play-page.mjs` writes the web page from it. */
export const UPDATED = "28 December 2026";

export function policy(contact: string, play: boolean): { title: string; text: string[] }[] {
  return [
    { title: "In short", text: [
      "Taskmaster connects this phone to Taskmaster on your own computer. There are no ads and no analytics of ours, and we don’t run a server that receives your chats. We don’t sell your data.",
    ] },
    { title: "What the app sends, and where", text: [
      "To your computer: the messages, voice recordings, photos and files you send to your bots, your answers to their questions, and your taps while you control a bot’s screen. Your computer sends back chats, notices and pictures of its screen.",
      "Your computer passes what a task needs to the AI services you set up there. Their own privacy policies apply to that.",
    ] },
    { title: "How it travels", text: [
      "The connection is encrypted between the phone and the computer. When the two can’t reach each other straight, it goes through relay servers of the iroh project. They can’t read it, but like any server they see the IP addresses that connect.",
      "If you choose to pair through the cloud, chats and commands are stored in the Supabase project that you or your computer’s owner set up. The email address and password from the pairing link sign the phone in there. The password isn’t kept on the phone.",
    ] },
    { title: "What stays on the phone", text: [
      "Your paired computers with their access keys, your settings, reminders and words waiting to be sent. Android’s backup is turned off for the app. Removing a computer in the app deletes its key here, and deleting the app deletes the rest.",
    ] },
    { title: "Permissions", text: [
      "Camera: only to scan a pairing code. The pictures aren’t kept or sent. Google’s ML Kit reads the code on the phone, and sends Google technical data about the device, the app and how well it runs.",
      "Microphone: only after you start voice mode or a recording, or pick up a call from a bot. Bots call only if you switched that on. A notice stays visible while it listens, also with the screen locked, and you can end it there. Your words are turned into text by the phone’s speech service, often Google’s, under its own policy, or on your computer.",
      "Notifications: to tell you when a bot needs you or is done. A small notice shows while the app listens for that. You can turn it off under Connections, then Notifications.",
      ...(play ? [] : ["Calendar: only when you ask about your day. It stays on the phone unless you share your day with the model."]),
    ] },
    { title: "Reports", text: [
      "When you report a reply, the reply, your reason and your note reach us. We use them only to look into the report, and delete them within 12 months.",
    ] },
    { title: "Deleting your data", text: [
      "The app has no account of ours. Delete chats in Taskmaster on your computer, and data in your own Supabase project there. To have a report deleted, write to us.",
    ] },
    { title: "Children", text: ["Taskmaster is made for adults. It isn’t meant for children, and we don’t knowingly collect their data."] },
    { title: "Contact and changes", text: [
      (contact ? `Questions: ${contact}. ` : "") + `When this policy changes, the new one appears here with its date. Last changed: ${UPDATED}.`,
    ] },
  ];
}
