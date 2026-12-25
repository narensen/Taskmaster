# Taskmaster Browser Bridge (Chrome Extension)

Connect your signed-in Chrome browser directly to your local `tm-daemon` so Taskmaster bots can inspect structured page elements, click, type, manage tabs, and stream tab screenshots to desktop and phone — without an isolated headless browser.

## Install (Load Unpacked)

1. Open `chrome://extensions` in Chrome (or Chromium / Brave / Edge).
2. Turn on **Developer mode** (top right).
3. Click **Load unpacked** and select this `extension/` folder.
4. Click the Taskmaster toolbar icon, paste a pairing link or code from **Taskmaster → Connect → Chrome Extension**, and click **Connect**.

After an update of this folder, press the reload arrow on the extension in `chrome://extensions`.

## Test

`node --test extension/content.test.mjs extension/chrome.test.mjs` starts a real Chrome with its own empty profile, on a site that forbids eval. A bot can do the whole set of real tasks through the extension with `bench/real-tasks/run.py --my-chrome`.

## Safety

- Works in the tab the bot opened or was asked to use, never in Taskmaster's own tab, and never takes a picture of a tab that is not in front.

- Uses your authenticated local Taskmaster daemon token (`Authorization: Bearer`).
- Never automates internal browser pages (`chrome://`, `chrome-extension://`, `about:`).
- Pauses immediately when you click **Pause bot control** in the popup, web UI, or phone.
- Never attempts to bypass CAPTCHAs, 2FA, or anti-bot verification — surfaces them for you to complete directly.
- Asks for your explicit approval before sensitive actions (checkout, send, delete, publish) and respects your blocked domains list.
