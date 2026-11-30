//! The site's pages, re-rendered and published without a person (I6).
//!
//! A publish has to be visible on the edge within the minute D25 promises, and the edge serves objects, so something
//! has to write the objects. That something is not the origin's request path and not a cron on a laptop: it is this
//! loop, beside the listeners, which re-renders the public tree from the database and hands each page to the loopback
//! publish worker. The origin still holds no R2 token (D28); the pages travel the same hop game bytes do.
//!
//! Two properties keep it cheap and honest:
//!
//! * **The map is the digest.** A minute in which nothing changed produces the same manifest bytes, and the loop skips
//!   the upload entirely. Pages are content-addressed, so a changed page is a new key and an unchanged one is never
//!   written again.
//! * **The map is written last.** A Worker reading mid-publish never names an object that is not there yet; a killed
//!   render leaves the previous map valid, which is the same commit protocol the renderer documents.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::app::AppState;
use crate::error::Result;
use crate::shutdown::Shutdown;

/// How often the site is re-rendered. One minute is the Worker's own map TTL and the number D25 promises, so a publish
/// is visible in at most two of them.
pub const INTERVAL: Duration = Duration::from_secs(60);

/// What one pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Published {
    /// Page objects handed to the worker.
    pub objects: usize,
    /// Page objects the bucket already held.
    pub present: usize,
    /// Whether the map was written.
    pub map: bool,
}

/// Re-render the public tree and publish it when the map changed.
///
/// `previous` is the digest of the last map this process wrote, or `None` on the first pass. The returned digest is
/// what the next pass compares against.
///
/// # Errors
///
/// A render that cannot read its prose or assets, or a worker that refuses a page. Both are logged and retried on the
/// next tick; neither stops the origin.
pub async fn publish_once(state: &AppState, previous: Option<&str>) -> Result<(String, Published)> {
    let worker = state
        .publish_worker
        .as_ref()
        .ok_or_else(|| crate::error::Error::NotConfigured("security.publish_worker_url"))?;
    let capture = capture_dir();
    let manifest = crate::site_capture::write(state, &capture, &pages_dir(state)).await?;
    let map_bytes = fs::read(capture.join(crate::render::MANIFEST_KEY))?;
    let digest = crate::crypto::hex_lower(&crate::crypto::sha256(&map_bytes));
    if previous == Some(digest.as_str()) {
        return Ok((digest, Published::default()));
    }

    let mut published = Published::default();
    for page in &manifest.pages {
        let bytes = fs::read(capture.join(&page.object))?;
        match worker.put_site(&page.object, &bytes).await {
            Ok(crate::data::publish_worker::Stored::New) => published.objects += 1,
            Ok(crate::data::publish_worker::Stored::Present) => published.present += 1,
            Err(error) => {
                // The map is not written, so the edge keeps serving the previous page set rather than a half one.
                return Err(crate::error::Error::Config(format!(
                    "page {}: {error}",
                    page.object
                )));
            }
        }
    }
    let fallback = fs::read(capture.join(&manifest.fallback.object))?;
    match worker.put_site(&manifest.fallback.object, &fallback).await {
        Ok(crate::data::publish_worker::Stored::New) => published.objects += 1,
        Ok(crate::data::publish_worker::Stored::Present) => published.present += 1,
        Err(error) => {
            return Err(crate::error::Error::Config(format!(
                "fallback {}: {error}",
                manifest.fallback.object
            )));
        }
    }
    worker
        .put_site(crate::render::MANIFEST_KEY, &map_bytes)
        .await
        .map_err(|error| crate::error::Error::Config(format!("map: {error}")))?;
    published.map = true;
    Ok((digest, published))
}

/// Run the loop until shutdown.
///
/// Returns immediately when there is no database or no publish worker: a laptop with no bucket has nothing to publish,
/// and a deployment that moves no bytes is a supported state rather than an error.
pub async fn run(state: AppState, shutdown: Shutdown) {
    if state.db.is_none() || state.publish_worker.is_none() {
        tracing::info!("site publishing idle: no database or no publish worker");
        return;
    }
    tracing::info!(interval_secs = INTERVAL.as_secs(), "site publishing armed");
    let mut ticker = tokio::time::interval(INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick is immediate: a restart republishes what the last process wrote, which is what catches up a
    // publish that happened while the origin was down.
    let mut previous: Option<String> = None;
    loop {
        tokio::select! {
            () = shutdown.wait() => break,
            // A publish, a rollback or a rename asked for this page set to be re-rendered now.
            () = state.site_refresh.notified() => {}
            _ = ticker.tick() => {}
        }
        match publish_once(&state, previous.as_deref()).await {
            Ok((digest, published)) if published.map => {
                tracing::info!(
                    objects = published.objects,
                    present = published.present,
                    "site pages published"
                );
                previous = Some(digest);
            }
            Ok((digest, _)) => previous = Some(digest),
            Err(error) => tracing::error!(error = %error, "site pages could not be published"),
        }
    }
}

/// Where the capture is written. One directory for the process: a page's bytes are read back immediately, and the
/// renderer refuses to rewrite identical bytes.
fn capture_dir() -> PathBuf {
    std::env::temp_dir().join("decay-site-capture")
}

/// Where the copy pages live, resolved from the deployment rather than from the process's working directory.
///
/// The service's cwd is not part of its configuration, so three layouts are tried in order: beside the asset tree
/// (`static/../pages`), the source tree's own (`../website/pages`), and the working directory's (`pages`).
#[must_use]
pub fn pages_dir(state: &AppState) -> PathBuf {
    let static_dir = Path::new(&state.settings.assets.static_dir);
    let mut candidates = Vec::new();
    if let Some(parent) = static_dir.parent() {
        candidates.push(parent.join("pages"));
    }
    candidates.push(PathBuf::from("../website/pages"));
    candidates.push(PathBuf::from("pages"));
    for candidate in candidates {
        if candidate.join("about.html").is_file() {
            return candidate;
        }
    }
    PathBuf::from("pages")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i6_the_interval_is_the_minute_the_edge_promises() {
        assert_eq!(INTERVAL, Duration::from_secs(60));
    }
}
