//! In-app original-page view (issue #49).
//!
//! A native child webview (`CR24_VIEW_CHILD`) overlaid on the main window's
//! reading area, so feeds that only ship a summary — or sites that refuse to
//! be framed via `X-Frame-Options` — still render inside Papr.
//!
//! Security: child views in cr24 never receive `window.__cr24`, so remote
//! pages cannot reach the Rust backend.

use cr24::{AppHandle, ChildViewConfig};

/// Label of the single, reused original-page child webview.
const LABEL: &str = "page-view";

fn parse_url(url: &str) -> Result<url::Url, String> {
    let parsed: url::Url = url.parse().map_err(|_| format!("invalid url: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("unsupported url scheme: {}", parsed.scheme()));
    }
    Ok(parsed)
}

fn to_dip_bounds(x: f64, y: f64, width: f64, height: f64) -> (i32, i32, u32, u32) {
    (
        x.round() as i32,
        y.round() as i32,
        width.round().max(1.0) as u32,
        height.round().max(1.0) as u32,
    )
}

/// Show the original page at `url` over the given reading-area rectangle.
/// Reuses the existing child webview when already open (just navigate + move),
/// so switching articles doesn't flash a teardown/rebuild.
#[cr24::command]
pub async fn open_page_view(
    app: AppHandle,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let parsed = parse_url(&url)?;
    let (x, y, width, height) = to_dip_bounds(x, y, width, height);
    let window = app.window("main").ok_or("main window not found")?;
    window.add_child_view(
        ChildViewConfig::new(LABEL, parsed.as_str()).bounds(x, y, width, height),
    );
    Ok(())
}

/// Reposition/resize the open page view (window resized, sidebar toggled, …).
/// No-op when the view isn't open.
#[cr24::command]
pub async fn set_page_view_bounds(
    app: AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if let Some(window) = app.window("main") {
        let (x, y, width, height) = to_dip_bounds(x, y, width, height);
        window.set_child_view_bounds(LABEL, x, y, width, height);
    }
    Ok(())
}

/// Show or hide the open page view without tearing it down.
#[cr24::command]
pub async fn set_page_view_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    if let Some(window) = app.window("main") {
        window.set_child_view_visible(LABEL, visible);
    }
    Ok(())
}

/// Tear down the page view (left web mode, switched away, reader unmounted).
#[cr24::command]
pub async fn close_page_view(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.window("main") {
        window.close_child_view(LABEL);
    }
    Ok(())
}
