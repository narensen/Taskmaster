# Taskmaster phone web app

The phone web app is a static Vite build. It reuses the mobile relay client and talks directly to the paired Supabase project. Vercel only serves the interface. The PC must stay awake and run Taskmaster for commands to execute.

## Build and publish

From the repository root, run `npm run build:cloud --prefix web` and `npm run test:cloud --prefix web`. Deploy only `web/cloud/dist` to a trusted static Vercel project. The included headers limit connections to hosted Supabase projects. Keep third-party scripts, analytics, and password or service keys out of the build.

Set `VITE_TASKMASTER_PHONE_ORIGIN=https://your-app.vercel.app` in `web/.env.local` using the stable HTTPS origin without a trailing slash. Rebuild the desktop web app with `npm run build --prefix web` and install `web/dist`. Without this setting Devices retains the native phone pairing flow. Use `CLOUD_TEST_ORIGIN=https://your-app.vercel.app npm run test:cloud --prefix web` to test the public build using mocked Supabase responses.

## Pair

1. Open Devices → Cloud relay on the PC. Use Copy setup SQL to apply the current schema in Supabase, then Sync now.
2. Create a pairing QR. Scan it with the phone camera, check the destination, and tap Connect this phone. Alternatively paste the private link in the web app. Use a new offer for each browser.
3. Bookmark the clean site URL. The browser keeps the device session locally. A separate browser or standalone home-screen app may need its own pairing.

The pairing fragment includes a password. Keep it private even after activation. Use Devices to revoke a lost phone. Forget computer only removes the local session. The hosted interface uses the relay on both Wi-Fi and cellular. Direct LAN sessions stay separate. Desktop-only tools and arbitrary local file downloads are unavailable through the relay.

## Approve T3 Code from a paired phone

Use a desktop build with the phone origin configured above and publish the matching phone build. Keep Taskmaster, the cloud relay and T3 Connect running on the computer.

1. On the computer, copy the HTTPS MCP URL for this machine from T3 Code. In Taskmaster open Devices → T3 Code MCP → Phone sign-in. Check the phone site, paste the URL ending in `/mcp`, and choose **Save phone sign-in**.
2. In the paired phone browser, open **Inbox → Connect T3 Code**. Review the computer and permissions in T3 Connect. Approve only the access you want to grant.
3. Return in the same browser tab. Wait for **T3 Code connected and tools verified**. If the request expires, start again from Inbox. A new request replaces the previous one for that phone.

The computer keeps the PKCE verifier and MCP token. The paired relay carries a one-time authorization code, which the daemon clears from the command on completion. Taskmaster tests the new grant against local T3 Code before replacing the saved connection. Disabling phone sign-in prevents new sign-ins. Revoke existing grants in T3 Code and revoke lost phones under Devices.

## Bot notifications

Deploy the cloud build over HTTPS with /phone-sw.js at the origin root. Pair with an updated daemon and tap the bell to allow notifications. On iPhone, first add the site to the Home Screen and open it there. Tap the bell again to unsubscribe before forgetting the computer. Push subscriptions are independent of pairing.

Keep the computer online. The daemon sends approval requests, background bot results, Taskmaster run outcomes and T3 completion or failure alerts. Connect T3 as described above and allow one 15-second check before starting a test run. Close the phone app and confirm the notification arrives. Tapping it opens the cloud app.


## PersonaPlex

Select the paired computer at the top of Bots and tap **PersonaPlex**. Allow microphone access and keep the page visible. The [local worker](../../mobile/README.md#personaplex-on-a-pixel) runs on your computer. Cloud voice requires HTTPS, an updated daemon and Supabase Realtime with public Broadcast channels enabled.

The paired command queue carries ephemeral public keys and a random channel name. Both peers derive an AES-GCM key using P-256 ECDH and SHA-256. Broadcast carries encrypted Opus packets in both directions. Audio stays out of the command table. The peers trust the paired Supabase project for key exchange. Each call generates about 25 outgoing Broadcast events per second across both peers, plus deliveries. Check your project's Realtime allowance before long calls.

For an opt-in integration check from the repository root, run `node web/cloud/embed.mjs` then `node scripts/personaplex/cloud-check.cjs`. This uses the configured Supabase project, local GPU and synthetic microphone input in Chrome. It substitutes the offer exchange and checks the live audio path. Mobile logic tests cover the command request separately.
