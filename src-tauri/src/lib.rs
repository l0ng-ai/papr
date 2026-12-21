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

use cr24::dialog::{MessageButtons, MessageDialog, MessageLevel};
use cr24::menu::{Menu, MenuEvent, PredefinedMenuItem, Submenu};
use cr24::{App, AppHandle, ColorScheme, WindowConfig, WindowStatePlugin};
use ingestion::discovery::{self, DeepLink};
use state::AppState;
use std::fs;
use std::sync::{Arc, OnceLock};

const APP_ID: &str = "com.thomas.papr";
const READ_POOL_SIZE: usize = 4;

static ASSETS: cr24::EmbeddedAssets = cr24::embed_assets!("../dist");

/// Handle every URL delivered through the `papr://` deep-link scheme.
fn handle_deep_links(app: &AppHandle, urls: &[String]) {
    for raw in urls {
        if let Some(DeepLink::Subscribe { url }) = discovery::parse_deep_link(raw) {
            if let Some(window) = app.window("main") {
                window.show();
                window.unminimize();
                window.focus();
            }
            if let Ok(state) = app.state::<AppState>() {
                state.set_pending_deep_link(url.clone());
            }
            let _ = app.emit_all("deep-link-subscribe", &url);
        }
    }
}

/// Build the standard native application menu bar (so Cmd+C/V/A/Z/Q/H/M work).
fn build_app_menu() -> Menu {
    let menu = Menu::new();

    #[cfg(target_os = "macos")]
    {
        let app_sub = Submenu::new("Papr", true);
        let _ = app_sub.append(&PredefinedMenuItem::about(Some("About Papr"), None));
        let _ = app_sub.append(&PredefinedMenuItem::separator());
        let _ = app_sub.append(&PredefinedMenuItem::hide(None));
        let _ = app_sub.append(&PredefinedMenuItem::hide_others(None));
        let _ = app_sub.append(&PredefinedMenuItem::show_all(None));
        let _ = app_sub.append(&PredefinedMenuItem::separator());
        let _ = app_sub.append(&PredefinedMenuItem::quit(Some("Quit Papr")));
        let _ = menu.append(&app_sub);
    }

    let edit_sub = Submenu::new("Edit", true);
    let _ = edit_sub.append(&PredefinedMenuItem::undo(None));
    let _ = edit_sub.append(&PredefinedMenuItem::redo(None));
    let _ = edit_sub.append(&PredefinedMenuItem::separator());
    let _ = edit_sub.append(&PredefinedMenuItem::cut(None));
    let _ = edit_sub.append(&PredefinedMenuItem::copy(None));
    let _ = edit_sub.append(&PredefinedMenuItem::paste(None));
    let _ = edit_sub.append(&PredefinedMenuItem::select_all(None));
    let _ = menu.append(&edit_sub);

    let win_sub = Submenu::new("Window", true);
    let _ = win_sub.append(&PredefinedMenuItem::minimize(None));
    let _ = win_sub.append(&PredefinedMenuItem::close_window(None));
    let _ = menu.append(&win_sub);

    menu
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
        Err(error) => {
            MessageDialog::new()
                .set_level(MessageLevel::Error)
                .set_title("Papr — Unable to start")
                .set_description(format!(
                    "Papr could not open its database. Your data has not been reset. If you used a newer build, install a compatible version.\n\n{error}"
                ))
                .set_buttons(MessageButtons::Ok)
                .show();
            std::process::exit(1);
        }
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
    let handle_slot: Arc<OnceLock<AppHandle>> = Arc::new(OnceLock::new());
    let close_handle_slot = handle_slot.clone();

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
        .tray(move || tray::create_icon(&lang, unread, latest_fetch.as_deref()))
        .exit_on_all_windows_closed(false)
        .on_open_urls(|app, urls| handle_deep_links(&app, &urls))
        .on_reopen(|app| {
            if let Some(w) = app.window("main") {
                w.show();
                w.unminimize();
                w.focus();
            }
        })
        .on_close_requested(move |label| {
            #[cfg(target_os = "macos")]
            if label == "main" {
                if let Some(app) = close_handle_slot.get() {
                    if let Some(w) = app.window("main") {
                        w.hide();
                        return false;
                    }
                }
            }
            let _ = label;
            true
        })
        .commands(cr24::commands![
            commands::app_version,
            commands::autostart_is_enabled,
            commands::autostart_set_enabled,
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
        .plugin(WindowStatePlugin::for_identifier(APP_ID))
        .setup(move |app| {
            let _ = handle_slot.set(app.clone());

            // Wire native tray menu clicks.
            let menu_handle = app.clone();
            MenuEvent::set_event_handler(Some(move |event| {
                tray::handle_event(&menu_handle, event);
            }));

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

    if let Ok(port_str) = std::env::var("CR24_DEVTOOLS_PORT") {
        if let Ok(port) = port_str.parse::<u16>() {
            builder = builder.devtools_port(port);
        }
    }

    builder.run().expect("error while running Papr");
}
