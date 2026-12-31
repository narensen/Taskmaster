import assert from "node:assert/strict";
import test from "node:test";
import {
  AUTO_UPDATE_INITIAL_DELAY_MS,
  AUTO_UPDATE_INTERVAL_MS,
  AUTO_UPDATE_STORAGE_KEY,
  DISMISSED_VERSION_KEY,
  formatInstallProgress,
  formatUpdateReason,
  isValidWebUpdatePayload,
  parseAutoUpdatePref,
  shouldShowSettingsUpdateDot,
  shouldShowShellUpdateCard,
} from "./appUpdateLogic.ts";

test("constants have expected defaults", () => {
  assert.equal(AUTO_UPDATE_INITIAL_DELAY_MS, 15_000);
  assert.equal(AUTO_UPDATE_INTERVAL_MS, 4 * 60 * 60 * 1000);
  assert.equal(AUTO_UPDATE_STORAGE_KEY, "taskmaster.autoUpdate");
  assert.equal(DISMISSED_VERSION_KEY, "taskmaster.updateDismissedVersion");
});

test("parseAutoUpdatePref defaults to true and disables only on 0 or false", () => {
  assert.equal(parseAutoUpdatePref(null), true);
  assert.equal(parseAutoUpdatePref(undefined), true);
  assert.equal(parseAutoUpdatePref(""), true);
  assert.equal(parseAutoUpdatePref("1"), true);
  assert.equal(parseAutoUpdatePref("true"), true);
  assert.equal(parseAutoUpdatePref("0"), false);
  assert.equal(parseAutoUpdatePref("false"), false);
});

test("formatUpdateReason handles Error, plain string, punctuation, and empty values", () => {
  assert.equal(formatUpdateReason(new Error("network down")), " Network down.");
  assert.equal(formatUpdateReason("signature mismatch"), " Signature mismatch.");
  assert.equal(formatUpdateReason("already punctuated!"), " Already punctuated!");
  assert.equal(formatUpdateReason("question?"), " Question?");
  assert.equal(formatUpdateReason("   "), "");
  assert.equal(formatUpdateReason(null), "");
  assert.equal(formatUpdateReason(42), "");
});

test("formatInstallProgress covers starting, ready, unknown total, partial, and complete", () => {
  const fmt = (n) => `${Math.round(n / 1_000_000)} MB`;
  assert.equal(formatInstallProgress(null, fmt), "Starting the download…");
  assert.equal(formatInstallProgress({ downloaded: 0, total: null }, fmt), "Starting the download…");
  assert.equal(formatInstallProgress(null, fmt, true), "Installing update…");
  assert.equal(formatInstallProgress({ downloaded: 5_000_000, total: null }, fmt), "Downloading: 5 MB so far.");
  assert.equal(
    formatInstallProgress({ downloaded: 12_000_000, total: 48_000_000 }, fmt),
    "Downloading: 12 MB of 48 MB (25%).",
  );
  assert.equal(
    formatInstallProgress({ downloaded: 48_000_000, total: 48_000_000 }, fmt),
    "Downloaded. Checking and installing…",
  );
});

test("isValidWebUpdatePayload rejects empty or malformed objects and accepts valid payloads", () => {
  assert.equal(isValidWebUpdatePayload(null), false);
  assert.equal(isValidWebUpdatePayload(undefined), false);
  assert.equal(isValidWebUpdatePayload({}), false);
  assert.equal(isValidWebUpdatePayload({ update_available: true }), false);
  assert.equal(isValidWebUpdatePayload({ update_available: true, latest_version: "" }), false);
  assert.equal(isValidWebUpdatePayload({ update_available: "yes", latest_version: "3.1.0" }), false);
  assert.equal(
    isValidWebUpdatePayload({
      update_available: true,
      latest_version: "3.1.0",
      current_version: "3.0.0",
      asset_url: "https://example.com/app.tar.gz",
    }),
    true,
  );
  assert.equal(
    isValidWebUpdatePayload({
      update_available: false,
      latest_version: "3.0.0",
      current_version: "3.0.0",
      asset_url: null,
    }),
    true,
  );
});

test("shouldShowShellUpdateCard and shouldShowSettingsUpdateDot cover all update states", () => {
  // Idle / latest: neither shown
  assert.equal(
    shouldShowShellUpdateCard({ status: "idle", version: null, canInstall: false, dismissedVersion: null, doneDismissed: false }),
    false,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "idle", version: null, canInstall: false, dismissedVersion: null }),
    false,
  );

  // Available + installable + not dismissed: card shown, dot hidden
  assert.equal(
    shouldShowShellUpdateCard({ status: "available", version: "3.1.0", canInstall: true, dismissedVersion: null, doneDismissed: false }),
    true,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "available", version: "3.1.0", canInstall: true, dismissedVersion: null }),
    false,
  );

  // Available + installable + dismissed same version: card hidden, dot shown
  assert.equal(
    shouldShowShellUpdateCard({ status: "available", version: "3.1.0", canInstall: true, dismissedVersion: "3.1.0", doneDismissed: false }),
    false,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "available", version: "3.1.0", canInstall: true, dismissedVersion: "3.1.0" }),
    true,
  );

  // Newer version overrides previously dismissed version: card shown, dot hidden
  assert.equal(
    shouldShowShellUpdateCard({ status: "available", version: "3.2.0", canInstall: true, dismissedVersion: "3.1.0", doneDismissed: false }),
    true,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "available", version: "3.2.0", canInstall: true, dismissedVersion: "3.1.0" }),
    false,
  );

  // Available but not installable (e.g. missing asset_url in browser): neither shown
  assert.equal(
    shouldShowShellUpdateCard({ status: "available", version: "3.1.0", canInstall: false, dismissedVersion: null, doneDismissed: false }),
    false,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "available", version: "3.1.0", canInstall: false, dismissedVersion: "3.1.0" }),
    false,
  );

  // Installing: always shows card, never dot
  assert.equal(
    shouldShowShellUpdateCard({ status: "installing", version: "3.1.0", canInstall: true, dismissedVersion: "3.1.0", doneDismissed: true }),
    true,
  );
  assert.equal(
    shouldShowSettingsUpdateDot({ status: "installing", version: "3.1.0", canInstall: true, dismissedVersion: "3.1.0" }),
    false,
  );

  // Done: shows card until doneDismissed
  assert.equal(
    shouldShowShellUpdateCard({ status: "done", version: "3.1.0", canInstall: true, dismissedVersion: null, doneDismissed: false }),
    true,
  );
  assert.equal(
    shouldShowShellUpdateCard({ status: "done", version: "3.1.0", canInstall: true, dismissedVersion: null, doneDismissed: true }),
    false,
  );

  // Install failed: only stays in rail card when triggered from the rail and not dismissed
  assert.equal(
    shouldShowShellUpdateCard({
      status: "install-failed",
      version: "3.1.0",
      canInstall: true,
      dismissedVersion: null,
      doneDismissed: false,
      installSource: "rail",
    }),
    true,
  );
  assert.equal(
    shouldShowShellUpdateCard({
      status: "install-failed",
      version: "3.1.0",
      canInstall: true,
      dismissedVersion: null,
      doneDismissed: true,
      installSource: "rail",
    }),
    false,
  );
  assert.equal(
    shouldShowShellUpdateCard({
      status: "install-failed",
      version: "3.1.0",
      canInstall: true,
      dismissedVersion: null,
      doneDismissed: false,
      installSource: "settings",
    }),
    false,
  );
});
