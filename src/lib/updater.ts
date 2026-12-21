// In-app update check stub for the cr24 build.

import i18n from "../i18n";
import { toast } from "../toast";

export async function checkForUpdates({ silent }: { silent: boolean }): Promise<void> {
  if (!silent) {
    toast.show(i18n.t("update.upToDate"));
  }
}
