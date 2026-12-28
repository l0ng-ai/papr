// In-app auto-update.
//
// `updater.check()` loads the signed release manifest named in
// src-tauri/src/updates.rs and reports whether it has a newer version. When the
// user accepts, the archive is downloaded and verified, and `install()` quits the
// app, swaps the bundle and starts the new version.

import { updater } from "@cr24/api";
import * as api from "../api";
import i18n from "../i18n";
import { toast, useToasts, reportError } from "../toast";

// Guards against overlapping checks (startup auto-check racing a manual one).
let inFlight = false;

/**
 * Check for an update. `silent` suppresses the "you're up to date" and error
 * toasts — used for the unobtrusive check on launch; the manual button in
 * Settings passes `silent: false` so the user always gets feedback.
 */
export async function checkForUpdates({ silent }: { silent: boolean }): Promise<void> {
  if (inFlight) return;
  inFlight = true;
  try {
    if (!(await api.updatesEnabled())) {
      if (!silent) toast.show(i18n.t("update.unsupported"));
      return;
    }
    const update = await updater.check();
    if (update) {
      offerUpdate(update.version);
    } else if (!silent) {
      toast.show(i18n.t("update.upToDate"));
    }
  } catch (e) {
    // On launch a missing release feed just means "no update" — stay quiet. A
    // manual check surfaces the failure.
    if (!silent) reportError(e);
  } finally {
    inFlight = false;
  }
}

/** Raise a persistent toast offering to install `version` and relaunch. */
function offerUpdate(version: string): void {
  useToasts.getState().push({
    text: i18n.t("update.available", { version }),
    tone: "default",
    // Hold until the user acts; an update prompt shouldn't vanish on its own.
    duration: 3_600_000,
    action: {
      label: i18n.t("update.install"),
      run: () => void installAndRelaunch(),
    },
  });
}

async function installAndRelaunch(): Promise<void> {
  try {
    toast.show(i18n.t("update.installing"));
    await updater.download();
    await updater.install();
  } catch (e) {
    reportError(e);
  }
}
