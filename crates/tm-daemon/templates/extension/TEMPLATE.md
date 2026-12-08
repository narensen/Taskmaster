Stack: Chrome/Edge Manifest V3 Browser Extension (zero build tools required; load unpacked directly in chrome://extensions).

Keep permissions minimal (`activeTab`, `storage`). Popup UI lives in `popup.html`, `popup.css`, and `popup.js`. Background or content scripts belong in `background.js` / `content.js` declared in `manifest.json`.
