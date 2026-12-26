//! Share an inventory scan only with readers who were already waiting when
//! it began. Even an immediate follow-up must see new files and permissions.
use super::*;
use axum::{body::Bytes, http::header};
use tokio::sync::OnceCell;

#[derive(Default)]
pub(super) struct Listing {
    next: Mutex<Arc<OnceCell<Option<Bytes>>>>,
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Listing {
    pub(super) async fn read(
        &self,
        load: impl FnOnce() -> Result<Value> + Send + 'static,
    ) -> Response {
        let group = self.next.lock().unwrap().clone();
        let result = group
            .get_or_init(|| async {
                // Wait outside the blocking pool. Leave workers available for
                // status checks and downloads while the current scan finishes.
                let turn = self.turn.clone().lock_owned().await;
                {
                    let mut next = self.next.lock().unwrap();
                    // A replacement reader can take over if the first client
                    // disconnected mid-scan. Don't displace the following group.
                    if Arc::ptr_eq(&group, &next) {
                        *next = Arc::default();
                    }
                }
                tokio::task::spawn_blocking(move || -> Result<Bytes> {
                    // Dropping a disconnected client's future doesn't stop
                    // blocking file I/O. Keep the slot until that I/O ends.
                    let _turn = turn;
                    Ok(serde_json::to_vec(&load()?)?.into())
                })
                .await
                .ok()
                .and_then(Result::ok)
            })
            .await;
        match result {
            Some(data) => {
                ([(header::CONTENT_TYPE, "application/json")], data.clone()).into_response()
            }
            None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    async fn value(response: Response) -> Value {
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "application/json");
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn only_readers_waiting_before_the_scan_share_a_listing() {
        let listing = Listing::default();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let (started, first_running) = tokio::sync::oneshot::channel();
        let first = listing.read(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(std::time::Duration::from_secs(10))?;
            Ok(json!({"old":true}))
        });
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        first_running.await.unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let read = || {
            let calls = calls.clone();
            listing.read(move || Ok(json!({"scan":calls.fetch_add(1, Ordering::Relaxed)})))
        };
        // Poll both futures before releasing the prior scan. Neither can use
        // the first response, even though the first reader is still active.
        let a = read();
        let b = read();
        tokio::pin!(a, b);
        assert!(futures_util::poll!(&mut a).is_pending());
        assert!(futures_util::poll!(&mut b).is_pending());
        release.send(()).unwrap();
        let (old, a, b) = tokio::join!(first, a, b);
        assert_eq!(value(old).await["old"], true);
        assert_eq!(value(a).await["scan"], 0);
        assert_eq!(value(b).await["scan"], 0);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(value(read().await).await["scan"], 1);
    }

    #[tokio::test]
    async fn a_disconnected_reader_cannot_start_another_scan_while_its_worker_is_running() {
        let listing = Listing::default();
        let (release, blocked) = std::sync::mpsc::channel();
        let (started, running) = tokio::sync::oneshot::channel();
        let mut first = Box::pin(listing.read(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(std::time::Duration::from_secs(10))?;
            Ok(json!({"old":true}))
        }));
        assert!(futures_util::poll!(&mut first).is_pending());
        running.await.unwrap();
        drop(first);
        assert!(listing.turn.try_lock().is_err());

        let mut second = Box::pin(listing.read(|| Ok(json!("cancelled"))));
        let third = listing.read(|| Ok(json!("current")));
        tokio::pin!(third);
        assert!(futures_util::poll!(&mut second).is_pending());
        assert!(futures_util::poll!(&mut third).is_pending());
        drop(second);
        release.send(()).unwrap();
        assert_eq!(value(third.await).await, "current");
    }

    #[tokio::test]
    async fn a_failed_read_does_not_hold_an_earlier_result_or_block_a_retry() {
        let listing = Listing::default();
        let view = |allow| listing.read(move || Ok(json!({"allow":allow})));
        assert_eq!(value(view(true).await).await["allow"], true);
        let failed = listing.read(|| anyhow::bail!("test failure")).await;
        assert_eq!(failed.status(), 500);
        assert_eq!(value(view(false).await).await["allow"], false);
    }
}
