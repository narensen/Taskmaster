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
