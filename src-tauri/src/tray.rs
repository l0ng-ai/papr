//! Menu-bar tray: a localised, live-updating status menu.
//!
//! The icon is a monochrome template glyph (adapts to the light/dark menu
//! bar); the menu shows the unread count and last-refresh time and offers
//! quick actions. It is rebuilt after every refresh and on language change.

use crate::db;
use crate::models::ArticleQuery;
use crate::notify;
use crate::scheduler;
use crate::state::AppState;
use chrono::{NaiveDateTime, Utc};
use cr24::{AppHandle, Icon, MenuItem, Tray};

const ICON_PNG: &[u8] = include_bytes!("../icons/tray.png");

/// Format an elapsed-time string for a stored `datetime('now')` timestamp.
fn ago(lang: &str, iso: &str) -> String {
    let Ok(naive) = NaiveDateTime::parse_from_str(iso, "%Y-%m-%d %H:%M:%S") else {
        return iso.to_string();
    };
    let secs = (Utc::now() - naive.and_utc()).num_seconds().max(0);
    let (mins, hours, days) = (secs / 60, secs / 3600, secs / 86400);
    match lang {
        "zh" => {
            if mins < 1 {
                "刚刚".into()
            } else if mins < 60 {
                format!("{mins} 分钟前")
            } else if hours < 24 {
                format!("{hours} 小时前")
            } else {
                format!("{days} 天前")
            }
        }
        "ja" => {
            if mins < 1 {
                "たった今".into()
            } else if mins < 60 {
                format!("{mins} 分前")
            } else if hours < 24 {
                format!("{hours} 時間前")
            } else {
                format!("{days} 日前")
            }
        }
        _ => {
            if mins < 1 {
                "just now".into()
            } else if mins < 60 {
                format!("{mins}m ago")
            } else if hours < 24 {
                format!("{hours}h ago")
            } else {
                format!("{days}d ago")
            }
        }
    }
}

struct Labels {
    unread: String,
    refreshed: String,
    open: &'static str,
    refresh: &'static str,
    mark_all: &'static str,
    settings: &'static str,
    quit: &'static str,
}

fn labels(lang: &str, unread: i64, last: Option<&str>) -> Labels {
    let unread_line = match lang {
        "zh" => {
            if unread > 0 {
                format!("{unread} 篇未读")
            } else {
                "暂无未读".into()
            }
        }
        "ja" => {
            if unread > 0 {
                format!("未読 {unread} 件")
            } else {
                "未読なし".into()
            }
        }
        _ => {
            if unread > 0 {
                format!("{unread} unread")
            } else {
                "No unread articles".into()
            }
        }
    };
    let refreshed_line = match (lang, last) {
        ("zh", Some(t)) => format!("上次刷新：{}", ago("zh", t)),
        ("zh", None) => "尚未刷新".into(),
        ("ja", Some(t)) => format!("最終更新：{}", ago("ja", t)),
        ("ja", None) => "未更新".into(),
        (_, Some(t)) => format!("Updated {}", ago("en", t)),
        (_, None) => "Never refreshed".into(),
    };
    let (open, refresh, mark_all, settings, quit) = match lang {
        "zh" => (
            "打开 Papr",
            "立即刷新全部",
            "全部标为已读",
            "设置…",
            "退出 Papr",
        ),
        "ja" => (
            "Papr を開く",
            "今すぐすべて更新",
            "すべて既読にする",
            "設定…",
            "Papr を終了",
        ),
        _ => (
            "Open Papr",
            "Refresh All Now",
            "Mark All as Read",
            "Settings…",
            "Quit Papr",
        ),
    };
    Labels {
        unread: unread_line,
        refreshed: refreshed_line,
        open,
        refresh,
        mark_all,
        settings,
        quit,
    }
}

/// A line of text in the menu that cannot be chosen.
fn status_line(id: &str, label: String) -> MenuItem {
    MenuItem::Item {
        id: id.into(),
        label,
        enabled: false,
        accelerator: None,
    }
}

fn build_menu(lang: &str, unread: i64, last: Option<&str>) -> Vec<MenuItem> {
    let l = labels(lang, unread, last);
    vec![
        status_line("tray_unread", l.unread),
        status_line("tray_refreshed", l.refreshed),
        MenuItem::Separator,
        MenuItem::item("tray_open", l.open),
        MenuItem::Separator,
        MenuItem::item("tray_refresh", l.refresh),
        MenuItem::item("tray_markall", l.mark_all),
        MenuItem::Separator,
        MenuItem::item("tray_settings", l.settings),
        MenuItem::Separator,
        MenuItem::item("tray_quit", l.quit),
    ]
}

/// Bring the main window to the front, also when it is hidden or minimized.
pub fn show_window(app: &AppHandle) {
    if let Some(w) = app.window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.focus();
    }
}

/// Dispatch tray menu clicks. Wired via `AppBuilder::on_menu_event`.
pub fn handle_event(app: &AppHandle, id: &str) {
    match id {
        "tray_open" => show_window(app),
        "tray_refresh" => {
            let app2 = app.clone();
            app.spawn(async move {
                let _ = scheduler::refresh_all(&app2, None, false, scheduler::RefreshScope::All)
                    .await;
            });
        }
        "tray_markall" => {
            let app2 = app.clone();
            app.spawn(async move {
                if let Ok(state) = app2.state::<AppState>() {
                    let conn = state.db.lock().await;
                    let _ = db::mark_all_read(
                        &conn,
                        &ArticleQuery::All,
                        db::is_freshrss_connected(&conn),
                    );
                }
                let _ = app2.emit("feeds-updated", &0);
                notify::update_badge(&app2).await;
                refresh(&app2).await;
            });
        }
        "tray_settings" => {
            show_window(app);
            let _ = app.emit("tray-open-settings", &());
        }
        "tray_quit" => app.exit(),
        _ => {}
    }
}

/// Describe the tray icon for the given state.
pub fn describe(lang: &str, unread: i64, last: Option<&str>) -> Result<Tray, cr24::AppError> {
    let tray = Tray::new(Icon::from_png(ICON_PNG)?)
        .template(true)
        .tooltip("Papr")
        .menu(build_menu(lang, unread, last));
    Ok(if unread > 0 {
        tray.title(unread.to_string())
    } else {
        tray
    })
}

/// Rebuild the tray menu and menu-bar count from the current database state.
/// Called after refreshes, mark-all-read, data clears and language changes.
pub async fn refresh(app: &AppHandle) {
    let Ok(state) = app.state::<AppState>() else {
        return;
    };
    let (lang, unread, last) = {
        let conn = state.read().await;
        (
            db::get_setting(&conn, "language")
                .ok()
                .flatten()
                .unwrap_or_default(),
            db::count_unread(&conn).unwrap_or(0),
            db::latest_fetch(&conn).ok().flatten(),
        )
    };
    let shown = describe(&lang, unread, last.as_deref()).and_then(|tray| app.set_tray(Some(tray)));
    if let Err(e) = shown {
        log::warn!("tray update failed: {e}");
    }
}
