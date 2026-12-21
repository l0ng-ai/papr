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
use cr24::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use cr24::tray::{Icon, TrayIcon, TrayIconBuilder};
use cr24::AppHandle;

const TRAY_ID: &str = "papr-tray";
const ICON_PNG: &[u8] = include_bytes!("../icons/tray.png");

/// Decode the embedded PNG tray glyph into RGBA8 for `tray-icon`.
fn decode_icon() -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    decoder.set_transformations(
        png::Transformations::EXPAND
            | png::Transformations::STRIP_16
            | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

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

fn build_menu(lang: &str, unread: i64, last: Option<&str>) -> cr24::menu::Result<Menu> {
    let l = labels(lang, unread, last);
    let status = MenuItem::with_id("tray_unread", &l.unread, false, None);
    let refreshed = MenuItem::with_id("tray_refreshed", &l.refreshed, false, None);
    let open = MenuItem::with_id("tray_open", l.open, true, None);
    let refresh = MenuItem::with_id("tray_refresh", l.refresh, true, None);
    let mark = MenuItem::with_id("tray_markall", l.mark_all, true, None);
    let settings = MenuItem::with_id("tray_settings", l.settings, true, None);
    let quit = MenuItem::with_id("tray_quit", l.quit, true, None);
    let s1 = PredefinedMenuItem::separator();
    let s2 = PredefinedMenuItem::separator();
    let s3 = PredefinedMenuItem::separator();
    let s4 = PredefinedMenuItem::separator();
    Menu::with_items(&[
        &status, &refreshed, &s1, &open, &s2, &refresh, &mark, &s3, &settings, &s4, &quit,
    ])
}

fn show_window(app: &AppHandle) {
    if let Some(w) = app.window("main") {
        w.show();
        w.unminimize();
        w.focus();
    }
}

/// Dispatch tray menu clicks. Wired via `MenuEvent::set_event_handler` in `setup()`.
pub fn handle_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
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
                let _ = app2.emit_all("feeds-updated", &0);
                notify::update_badge(&app2).await;
                refresh(&app2).await;
            });
        }
        "tray_settings" => {
            show_window(app);
            let _ = app.emit_all("tray-open-settings", &());
        }
        "tray_quit" => app.exit(),
        _ => {}
    }
}

/// Create the initial tray icon on the UI thread at startup.
pub fn create_icon(lang: &str, unread: i64, last: Option<&str>) -> Option<TrayIcon> {
    let menu = build_menu(lang, unread, last).ok()?;
    let mut builder = TrayIconBuilder::new()
        .with_id(TRAY_ID)
        .with_tooltip("Papr")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true);
    if let Some(icon) = decode_icon() {
        builder = builder.with_icon(icon).with_icon_as_template(true);
    }
    if unread > 0 {
        builder = builder.with_title(unread.to_string());
    }
    builder.build().ok()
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
    app.with_tray(move |tray| {
        if let Ok(menu) = build_menu(&lang, unread, last.as_deref()) {
            tray.set_menu(Some(Box::new(menu)));
        }
        // Pass an empty string rather than `None` to clear the count on macOS.
        tray.set_title(Some(if unread > 0 {
            unread.to_string()
        } else {
            String::new()
        }));
    });
}
