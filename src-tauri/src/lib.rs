//! Papr — a local-first RSS reader built on cr24.
//!
//! Opens the SQLite database, paints the initial themed window backing before
//! the first frame, installs the native menu bar and tray, and starts the
//! background refresh scheduler.

pub use papr_core::{ai, db, error, extraction, ingestion, models, opml, sanitize, sync};

mod commands;
mod notify;
mod page_view;
mod scheduler;
mod state;
mod translate;
mod tray;
mod updates;

use cr24::{
    App, AppHandle, ColorScheme, MenuItem, MenuRole, MessageDialog, MessageKind, SubmenuRole,
    WindowConfig, WindowStatePlugin,
};
use cr24_plugin_autostart::{Autostart, AutostartPlugin};
use cr24_plugin_deep_link::DeepLinkPlugin;
use ingestion::discovery::{self, DeepLink};
use state::AppState;
use std::fs;
use std::sync::Arc;

const APP_ID: &str = "com.thomas.papr";
/// Development builds must not hand their launch over to an installed Papr.
const INSTANCE_ID: &str = if cfg!(debug_assertions) {
    "com.thomas.papr.dev"
} else {
    APP_ID
};
const READ_POOL_SIZE: usize = 4;

static ASSETS: cr24::EmbeddedAssets = cr24::embed_assets!("../dist");

/// Handle every URL delivered through the `papr://` deep-link scheme.
fn handle_deep_links(app: &AppHandle, urls: &[String]) {
    for raw in urls {
        if let Some(DeepLink::Subscribe { url }) = discovery::parse_deep_link(raw) {
            tray::show_window(app);
            if let Ok(state) = app.state::<AppState>() {
                state.set_pending_deep_link(url.clone());
            }
            let _ = app.emit("deep-link-subscribe", &url);
        }
    }
}

/// Build the standard native application menu bar (so Cmd+C/V/A/Z/Q/H/M work).
fn build_app_menu() -> Vec<MenuItem> {
    let labelled = |role, label: &str| MenuItem::Role {
        role,
        label: Some(label.into()),
    };
    let mut menu = Vec::new();
    if cfg!(target_os = "macos") {
        menu.push(MenuItem::submenu(
            "Papr",
            vec![
                labelled(MenuRole::About, "About Papr"),
                MenuItem::Separator,
                MenuItem::role(MenuRole::Services),
                MenuItem::Separator,
                MenuItem::role(MenuRole::Hide),
                MenuItem::role(MenuRole::HideOthers),
                MenuItem::role(MenuRole::ShowAll),
                MenuItem::Separator,
                labelled(MenuRole::Quit, "Quit Papr"),
            ],
        ));
    }
    menu.push(MenuItem::submenu(
        "Edit",
        vec![
            MenuItem::role(MenuRole::Undo),
            MenuItem::role(MenuRole::Redo),
            MenuItem::Separator,
            MenuItem::role(MenuRole::Cut),
            MenuItem::role(MenuRole::Copy),
            MenuItem::role(MenuRole::Paste),
            MenuItem::role(MenuRole::SelectAll),
        ],
    ));
    menu.push(MenuItem::Submenu {
        label: "Window".into(),
        enabled: true,
        checked: false,
        role: Some(SubmenuRole::Window),
        items: vec![
            MenuItem::role(MenuRole::Minimize),
            MenuItem::role(MenuRole::CloseWindow),
        ],
    });
    menu
}

/// Tell the user why Papr cannot start, then end with a failure status.
fn fail_to_start(message: String) -> ! {
    log::error!("{message}");
    let shown = App::builder()
        .identifier(APP_ID)
        .ephemeral()
        .create_default_window(false)
        .exit_on_all_windows_closed(false)
        .setup(move |app| {
            let handle = app.clone();
            app.spawn(async move {
                MessageDialog::new(message)
                    .title("Papr — Unable to start")
                    .kind(MessageKind::Error)
                    .show()
                    .await;
                handle.exit();
            });
        })
        .run();
    if let Err(e) = shown {
        eprintln!("cannot show the startup error: {e}");
    }
    std::process::exit(1);
}

/// Compute the initial `(r, g, b)` backing color and Blink `ColorScheme` from
/// the persisted settings so the window paints in the matching theme before
/// the webview's first frame.
fn resolve_initial_appearance(
    palette: Option<&str>,
    mode: Option<&str>,
    theme: Option<&str>,
    dark_shade: Option<&str>,
) -> ((u8, u8, u8), ColorScheme) {
    let scheme = match mode {
        Some("dark") => ColorScheme::Dark,
        Some("light") => ColorScheme::Light,
        _ => match theme {
            Some("dark") => ColorScheme::Dark,
            Some("light") => ColorScheme::Light,
            _ => ColorScheme::System,
        },
    };
    let is_dark = match scheme {
        ColorScheme::Dark => true,
        ColorScheme::Light => false,
        ColorScheme::System => cr24::engine::platform::is_dark_mode(),
    };
    let pal = palette.unwrap_or("paper");
    let rgb = match (pal, is_dark) {
        ("frost", false) => (0xFF, 0xFF, 0xFF),
        ("frost", true) => (0x1D, 0x1F, 0x23),
        ("contrast", false) => (0xFF, 0xFF, 0xFF),
        ("contrast", true) => (0x00, 0x00, 0x00),
        (_, true) => match dark_shade {
            Some("dimmer") => (0x1C, 0x17, 0x15),
            Some("black") => (0x15, 0x10, 0x0F),
            _ => (0x1D, 0x1E, 0x1F),
        },
        (_, false) => (0xFB, 0xF9, 0xF3),
    };
    (rgb, scheme)
}

/// Versions up to 0.16 registered the login item under the product name. Replace it,
/// or turning the setting off would leave the old one behind.
#[cfg(target_os = "macos")]
fn adopt_old_login_item(app: &AppHandle) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let old = std::path::Path::new(&home).join("Library/LaunchAgents/Papr.plist");
    if !old.exists() {
        return;
    }
    let Ok(autostart) = app.state::<Arc<Autostart>>() else {
        return;
    };
    let replaced = autostart
        .enable()
        .map_err(|e| e.to_string())
        .and_then(|()| fs::remove_file(&old).map_err(|e| e.to_string()));
    if let Err(e) = replaced {
        log::warn!("cannot replace the old login item: {e}");
    }
}

pub fn run() {
    // ── Database & data directory ────────────────────────────────────
    let data_dir = cr24::paths::data_dir(APP_ID).unwrap_or_else(|| {
        std::env::temp_dir().join(APP_ID)
    });
    let opened = (|| -> Result<_, Box<dyn std::error::Error>> {
        fs::create_dir_all(&data_dir)?;
        let db_path = data_dir.join("papr.db");
        let conn = db::open(&db_path)?;
        let readers = (0..READ_POOL_SIZE)
            .map(|_| db::open_reader(&db_path))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((conn, readers, db_path))
    })();

    let (conn, readers, db_path) = match opened {
        Ok(connections) => connections,
        Err(error) => fail_to_start(format!(
            "Papr could not open its database. Your data has not been reset. If you used a newer build, install a compatible version.\n\n{error}"
        )),
    };

    let http = ingestion::fetch::build_client_from_settings(&conn);
    let lang = db::get_setting(&conn, "language")
        .ok()
        .flatten()
        .unwrap_or_default();
    let unread = db::count_unread(&conn).unwrap_or(0);
    let latest_fetch = db::latest_fetch(&conn).ok().flatten();
    let palette = db::get_setting(&conn, "palette").ok().flatten();
    let mode = db::get_setting(&conn, "mode").ok().flatten();
    let theme = db::get_setting(&conn, "theme").ok().flatten();
    let dark_shade = db::get_setting(&conn, "dark_shade").ok().flatten();

    let ((bg_r, bg_g, bg_b), initial_scheme) = resolve_initial_appearance(
        palette.as_deref(),
        mode.as_deref(),
        theme.as_deref(),
        dark_shade.as_deref(),
    );

    let app_state = AppState::new(conn, readers, http);

    let main_window = WindowConfig::new("main")
        .title("Papr")
        .size(1280, 820)
        .min_size(920, 560)
        .center(true)
        .titlebar_overlay(true)
        .traffic_light_position(13, 19)
        .background_color(bg_r, bg_g, bg_b)
        .color_scheme(initial_scheme);

    let mut builder = App::builder()
        .identifier(APP_ID)
        .assets(ASSETS)
        .user_data_dir(data_dir.join("webdata"))
        .state(app_state)
        .menu(build_app_menu())
        .on_menu_event(|app, id| tray::handle_event(&app, id))
        // On macOS the close button only hides the window; elsewhere it quits.
        .exit_on_all_windows_closed(!cfg!(target_os = "macos"))
        .on_close_requested(|app, label| {
            if cfg!(target_os = "macos") && label == "main" {
                if let Some(window) = app.window(label) {
                    return window.hide().is_err();
                }
            }
            true
        })
        .on_reopen(|app| tray::show_window(&app))
        // Windows and Linux start another process for a `papr://` link.
        .single_instance(INSTANCE_ID, |app, _launch| tray::show_window(&app))
        .plugin(DeepLinkPlugin::new(["papr"]).on_open(|app, urls| handle_deep_links(&app, urls)))
        .plugin(AutostartPlugin::new())
        .commands(cr24::commands![
            commands::app_version,
            commands::updates_enabled,
            commands::list_folders,
            commands::create_folder,
            commands::rename_folder,
            commands::delete_folder,
            commands::list_feeds,
            commands::add_feed,
            commands::search_feed_directory,
            commands::delete_feed,
            commands::move_feed,
            commands::set_feed_refresh_interval,
            commands::set_feed_auto_translate,
            commands::set_feed_open_mode,
            commands::rename_feed,
            commands::refresh_feeds,
            commands::list_articles,
            commands::article_index,
            commands::get_article,
            commands::mark_read,
            commands::mark_starred,
            commands::mark_read_later,
            commands::mark_all_read,
            commands::smart_counts,
            commands::extract_fulltext,
            commands::fetch_image,
            commands::save_image,
            commands::import_opml,
            commands::export_opml,
            commands::save_text_file,
            commands::get_setting,
            commands::set_setting,
            commands::configure_ai_provider,
            commands::ai_test,
            commands::ai_summarize,
            commands::ai_ask,
            commands::ai_digest,
            commands::ai_translate,
            commands::translate_article_preview,
            commands::storage_stats,
            commands::cleanup_articles,
            commands::vacuum_db,
            commands::reset_settings,
            commands::clear_all_data,
            commands::apply_network_settings,
            commands::freshrss_connect,
            commands::freshrss_disconnect,
            commands::freshrss_status,
            commands::freshrss_sync,
            commands::refresh_tray,
            commands::take_pending_deep_link,
            commands::list_tags,
            commands::create_tag,
            commands::rename_tag,
            commands::set_tag_color,
            commands::delete_tag,
            commands::set_article_tag,
            commands::reorder_tags,
            commands::list_rules,
            commands::create_rule,
            commands::update_rule,
            commands::delete_rule,
            commands::preview_rule,
            commands::apply_rule_to_existing,
            commands::add_newsletter_source,
            commands::list_newsletter_sources,
            commands::remove_newsletter_source,
            commands::create_highlight,
            commands::list_highlights,
            commands::list_all_highlights,
            commands::update_highlight_note,
            commands::set_highlight_color,
            commands::delete_highlight,
            page_view::open_page_view,
            page_view::set_page_view_bounds,
            page_view::set_page_view_visible,
            page_view::close_page_view,
        ])
        .window(main_window)
        .plugin(WindowStatePlugin::new())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            if !cfg!(debug_assertions) {
                adopt_old_login_item(&app);
            }

            // Start the background refresh scheduler.
            scheduler::spawn_scheduler(app.clone());

            // Reflect the current unread count on the Dock badge at launch.
            let badge_handle = app.clone();
            app.spawn(async move {
                notify::update_badge(&badge_handle).await;
            });

            // One-time card-thumbnail backfill.
            let bf_handle = app.clone();
            let bf_db_path = db_path.clone();
            app.spawn(async move {
                let updates = tokio::task::spawn_blocking(move || {
                    let conn = db::open_reader(&bf_db_path).ok()?;
                    if db::get_setting(&conn, "card_image_backfill_v2")
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        return None;
                    }
                    Some(db::card_image_backfill_scan(&conn).unwrap_or_default())
                })
                .await
                .ok()
                .flatten();
                let Some(updates) = updates else { return };
                if let Ok(state) = bf_handle.state::<AppState>() {
                    let conn = state.db.lock().await;
                    let _ = db::apply_card_images(&conn, &updates);
                    let _ = db::set_setting(&conn, "card_image_backfill_v2", "1");
                }
            });
        });

    match tray::describe(&lang, unread, latest_fetch.as_deref()) {
        Ok(tray) => builder = builder.tray(tray),
        Err(e) => log::warn!("no tray icon: {e}"),
    }
    if let Some(updater) = updates::plugin() {
        builder = builder.plugin(updater);
    }

    builder.run().expect("error while running Papr");
}
