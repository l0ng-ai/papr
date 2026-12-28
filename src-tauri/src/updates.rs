//! Signed in-app updates.

use cr24_plugin_updater::UpdaterPlugin;

/// Verifies release manifests. Baked in from `PAPR_UPDATE_PUBLIC_KEY` at build
/// time (`cr24 signer keygen` prints it); builds without it have no updater.
pub const PUBLIC_KEY: Option<&str> = option_env!("PAPR_UPDATE_PUBLIC_KEY");

/// Has its own file name: installed 0.16 and older versions poll `latest.json`,
/// which has another format and signature.
const ENDPOINT: &str =
    "https://github.com/l0ng-ai/papr/releases/latest/download/cr24-latest.json";

pub fn plugin() -> Option<UpdaterPlugin> {
    PUBLIC_KEY.map(|key| UpdaterPlugin::new(env!("CARGO_PKG_VERSION"), ENDPOINT, key))
}
