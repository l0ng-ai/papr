//! System notifications for new articles and the Dock unread badge.

use crate::db;
use crate::db::setting_flag as flag;
use crate::state::AppState;
use chrono::{Local, Timelike};
use cr24::{AppHandle, Notification};

/// Refresh the Dock badge to the unread count (or clear it when disabled).
pub async fn update_badge(app: &AppHandle) {
    let Ok(state) = app.state::<AppState>() else {
        return;
    };
    let count = {
        let conn = state.read().await;
        if !flag(&conn, "notify_badge", true) {
            0
        } else {
            db::count_unread(&conn).unwrap_or(0)
        }
    };
    if count > 0 {
        let label = count.to_string();
        app.set_dock_badge(Some(&label));
    } else {
        app.set_dock_badge(None);
    }
}

/// Localised "new articles" notification body for the active UI language.
fn new_articles_body(lang: &str, count: usize) -> String {
    match lang {
        "zh" => format!("{count} 篇新文章"),
        "ja" => format!("新着記事 {count} 件"),
        _ => format!("{count} new article{}", if count == 1 { "" } else { "s" }),
    }
}

/// Show a "new articles" notification, honouring the notification preferences
/// (enabled, sound, night do-not-disturb window).
pub async fn notify_new_articles(app: &AppHandle, count: usize) {
    if count == 0 {
        return;
    }
    // Skip the notification when the window is already focused.
    let focused = app
        .window("main")
        .is_some_and(|w| w.is_focused().unwrap_or(false));
    if focused {
        return;
    }
    let Ok(state) = app.state::<AppState>() else {
        return;
    };
    let (sound, lang) = {
        let conn = state.read().await;
        if !flag(&conn, "notify_enabled", true) {
            return;
        }
        if flag(&conn, "notify_dnd_night", false) {
            let hour = Local::now().hour();
            if !(8..22).contains(&hour) {
                return;
            }
        }
        let lang = db::get_setting(&conn, "language")
            .ok()
            .flatten()
            .unwrap_or_default();
        (flag(&conn, "notify_sound", false), lang)
    };

    let notification = Notification::new("Papr")
        .body(new_articles_body(&lang, count))
        .sound(sound);
    if let Err(e) = app.show_notification(&notification) {
        log::warn!("notification failed: {e}");
    }
}
