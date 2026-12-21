//! The desktop refresh scheduler: a cr24-aware wrapper around the UI-free
//! [`papr_core::ingestion::refresh::refresh_core`].

use crate::error::{AppError, AppResult};
use crate::ingestion::refresh;
use crate::models::RefreshProgress;
use crate::state::AppState;
use crate::{notify, sync, tray};
use cr24::{AppHandle, Channel};
use std::time::Duration;

// Re-exported so existing callers (`commands`, `tray`) keep referring to
// `scheduler::RefreshScope` / `scheduler::NEWSLETTER_POLL_TIMEOUT_SECS`.
pub use refresh::{RefreshScope, NEWSLETTER_POLL_TIMEOUT_SECS};

/// Refresh feeds selected by `scope`, streaming per-feed progress over
/// `progress` when provided, then running the desktop-only tail: emit
/// `feeds-updated`, notify, reconcile with FreshRSS, and refresh the tray.
/// Returns the new-article count.
pub async fn refresh_all(
    app: &AppHandle,
    progress: Option<Channel<RefreshProgress>>,
    wait_if_busy: bool,
    scope: RefreshScope,
) -> AppResult<usize> {
    let state = app
        .state::<AppState>()
        .map_err(|e| AppError::other(e.to_string()))?;

    let _refresh_guard = if wait_if_busy {
        state.refresh_lock.lock().await
    } else {
        match state.refresh_lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                log::debug!("refresh already in progress; skipping this run");
                if let Some(p) = &progress {
                    let _ = p.send(&RefreshProgress::Started { total: 0 });
                    let _ = p.send(&RefreshProgress::Finished { new_articles: 0 });
                }
                return Ok(0);
            }
        }
    };

    let client = state.http();
    let summary = refresh::refresh_core(&state.db, &client, scope, |event| {
        if let Some(p) = &progress {
            let _ = p.send(&event);
        }
    })
    .await?;

    if !summary.ran {
        return Ok(0);
    }

    let total_new = summary.new_articles;
    let _ = app.emit_all("feeds-updated", &total_new);

    notify::notify_new_articles(app, total_new).await;

    match sync::run_if_connected(&state.db, &client).await {
        Ok(true) => {
            let _ = app.emit_all("feeds-updated", &0);
        }
        Ok(false) => {}
        Err(e) => log::warn!("sync failed: {e}"),
    }

    notify::update_badge(app).await;
    tray::refresh(app).await;
    Ok(total_new)
}

/// How often the background loop wakes to look for *due* feeds.
const SCHEDULER_TICK: Duration = Duration::from_secs(60);

/// Spawn the background refresh loop.
pub fn spawn_scheduler(app: AppHandle) {
    let app2 = app.clone();
    app.spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        loop {
            if let Err(e) = refresh_all(&app2, None, false, RefreshScope::Due).await {
                log::warn!("scheduled refresh failed: {e}");
            }
            tokio::time::sleep(SCHEDULER_TICK).await;
        }
    });
}
