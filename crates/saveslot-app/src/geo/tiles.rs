//! Map tiles (ADR-048): downloaded only when the user turned tiles on and gave a URL template.
//! Requests go to a few dedicated OS threads with a blocking HTTP client (`ureq`), so nothing
//! blocks the main thread or an async executor, and the app owns no async runtime. Replies come
//! back over a oneshot channel any executor can await. Tiles are kept in a bounded cache shared by
//! every map; an evicted tile is also dropped from GPUI's image cache.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_channel::oneshot;
use gpui_kit::{App, Global, Image, ImageFormat};
use saveslot_core::value_edit::{ImageKind, image_kind};

/// Tiles kept in memory (about 25 MB of decoded 256 px tiles).
const CACHE_TILES: usize = 384;
const WORKERS: usize = 4;
/// A tile server that takes longer than this is given up on for this tile.
const TIMEOUT: Duration = Duration::from_secs(15);
/// No tile is this large; a bigger answer is not a tile.
const MAX_TILE_BYTES: u64 = 4 * 1024 * 1024;

pub(super) enum TileState {
    Loading,
    Ready(Arc<Image>),
    /// Not retried while the map is open: a server that refuses once usually refuses again.
    Failed,
}

struct Job {
    url: String,
    reply: oneshot::Sender<Result<Vec<u8>, String>>,
}

#[derive(Default)]
pub(super) struct TileStore {
    tiles: HashMap<String, TileState>,
    /// Oldest first, for eviction.
    order: VecDeque<String>,
    jobs: Option<Sender<Job>>,
}

impl Global for TileStore {}

impl TileStore {
    pub(super) fn get(cx: &App, url: &str) -> Option<Arc<Image>> {
        match cx.try_global::<TileStore>()?.tiles.get(url)? {
            TileState::Ready(image) => Some(image.clone()),
            TileState::Loading | TileState::Failed => None,
        }
    }

    pub(super) fn known(cx: &App, url: &str) -> bool {
        cx.try_global::<TileStore>()
            .is_some_and(|s| s.tiles.contains_key(url))
    }

    /// Start downloading `url`; the receiver gets its bytes. `None` when it is already known.
    pub(super) fn request(
        cx: &mut App,
        url: String,
    ) -> Option<oneshot::Receiver<Result<Vec<u8>, String>>> {
        let store = cx.default_global::<TileStore>();
        if store.tiles.contains_key(&url) {
            return None;
        }
        let jobs = store.jobs.get_or_insert_with(start_workers);
        let (reply, rx) = oneshot::channel();
        // A send fails only once every worker has gone; the tile then shows as failed.
        let _ = jobs.send(Job {
            url: url.clone(),
            reply,
        });
        store.tiles.insert(url.clone(), TileState::Loading);
        store.order.push_back(url);
        Some(rx)
    }

    /// File the download's outcome.
    pub(super) fn finish(cx: &mut App, url: &str, bytes: Result<Vec<u8>, String>) {
        let state = match bytes.ok().and_then(|b| Some((format(&b)?, b))) {
            Some((format, b)) => TileState::Ready(Arc::new(Image::from_bytes(format, b))),
            None => TileState::Failed,
        };
        let store = cx.default_global::<TileStore>();
        if let Some(slot) = store.tiles.get_mut(url) {
            *slot = state;
        }
        let mut evicted = Vec::new();
        while store.order.len() > CACHE_TILES {
            let Some(old) = store.order.pop_front() else {
                break;
            };
            if let Some(TileState::Ready(image)) = store.tiles.remove(&old) {
                evicted.push(image);
            }
        }
        for image in evicted {
            image.remove_asset(cx);
        }
    }
}

fn format(bytes: &[u8]) -> Option<ImageFormat> {
    Some(match image_kind(bytes)? {
        ImageKind::Png => ImageFormat::Png,
        ImageKind::Jpeg => ImageFormat::Jpeg,
        ImageKind::Gif => ImageFormat::Gif,
        ImageKind::Webp => ImageFormat::Webp,
    })
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(saveslot_pg::crypto_provider())
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(TIMEOUT))
        // Tile servers ask clients to identify themselves; this names the program only.
        .user_agent(concat!(
            "SaveSlot/",
            env!("CARGO_PKG_VERSION"),
            " (map tiles)"
        ))
        .build();
    ureq::Agent::new_with_config(config)
}

fn start_workers() -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    let agent = agent();
    for i in 0..WORKERS {
        let (rx, agent) = (rx.clone(), agent.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("saveslot-tiles-{i}"))
            .spawn(move || work(&rx, &agent));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start a map tile thread");
        }
    }
    tx
}

fn work(rx: &Mutex<Receiver<Job>>, agent: &ureq::Agent) {
    loop {
        // The lock is held only while waiting for the next job.
        let job = match rx.lock() {
            Ok(rx) => rx.recv(),
            Err(_) => return,
        };
        let Ok(job) = job else { return };
        let result = agent
            .get(&job.url)
            .call()
            .and_then(|mut r| {
                r.body_mut()
                    .with_config()
                    .limit(MAX_TILE_BYTES)
                    .read_to_vec()
            })
            .map_err(|e| e.to_string());
        if let Err(e) = &result {
            // The URL is the user's tile server, not a database; it may carry an API key, so
            // only the error is logged.
            tracing::debug!(error = %e, "map tile not loaded");
        }
        let _ = job.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client has no crypto backend of its own: without one it fails before it says a word.
    #[test]
    fn a_tile_server_is_greeted_over_tls() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = server.local_addr().expect("a bound address").port();
        let greeting = std::thread::spawn(move || {
            use std::io::Read as _;
            let (mut stream, _) = server.accept().expect("the client connects");
            let mut first = [0; 1];
            stream.read_exact(&mut first).map(|()| first[0])
        });
        let answer = agent().get(format!("https://127.0.0.1:{port}/")).call();
        assert!(answer.is_err(), "the server hangs up");
        // 22: a TLS handshake record.
        assert_eq!(greeting.join().expect("the server ran").ok(), Some(22));
    }
}
