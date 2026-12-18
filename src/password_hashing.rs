//! Password hashing and verification (Argon2, via password-auth), kept off the
//! async worker threads.
//!
//! Each hash or check takes about 20 ms of CPU and allocates the 19 MiB Argon2
//! memory block. Run on the async workers, it stalled them, and every worker
//! that ever hashed kept its own copy of that block in glibc's per-thread
//! arena, so concurrent logins ratcheted the 512 MB instance's memory up. Here
//! the work runs on Tokio's blocking pool, at most MAX_CONCURRENT at a time:
//! more logins at once wait their turn instead of adding to the peak.

use base64::{prelude::BASE64_STANDARD_NO_PAD, Engine};
use rand::{thread_rng, RngCore};
use tokio::sync::Semaphore;

const MAX_CONCURRENT: usize = 2;

static PERMITS: Semaphore = Semaphore::const_new(MAX_CONCURRENT);

lazy_static::lazy_static! {
    /// The hash of a random password, checked when there is no real one to
    /// check, so that the answer takes as long either way
    static ref DUMMY_HASH: String = password_auth::generate_hash({
        let mut bytes = [0u8; 32];
        thread_rng().fill_bytes(&mut bytes);
        BASE64_STANDARD_NO_PAD.encode(bytes)
    });
}

/// Runs `f` on the blocking pool once a permit is free
async fn run_limited<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let _permit = PERMITS.acquire().await.expect("password semaphore is never closed");
    tokio::task::spawn_blocking(f).await.expect("password hashing panicked")
}

/// A new hash of `password`, to store
pub async fn hash(password: &str) -> String {
    let password = password.to_string();
    run_limited(move || password_auth::generate_hash(password)).await
}

/// Whether `password` matches the stored `hash`
pub async fn verify(password: &str, hash: &str) -> bool {
    let (password, hash) = (password.to_string(), hash.to_string());
    run_limited(move || password_auth::verify_password(password, &hash).is_ok()).await
}

/// Checks `password` against a throwaway hash, taking as long as `verify`
pub async fn verify_dummy(password: &str) {
    let password = password.to_string();
    run_limited(move || { let _ = password_auth::verify_password(password, &DUMMY_HASH); }).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    #[tokio::test]
    async fn test_hash_and_verify() {
        let hash = hash("correct horse").await;
        assert!(verify("correct horse", &hash).await);
        assert!(!verify("wrong horse", &hash).await);
        assert!(!verify("correct horse", "not a hash").await);
        verify_dummy("anything").await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn test_at_most_max_concurrent() {
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let tasks: Vec<_> = (0..8).map(|_| {
            let (running, most) = (running.clone(), most.clone());
            tokio::spawn(run_limited(move || {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(30));
                running.fetch_sub(1, Ordering::SeqCst);
            }))
        }).collect();
        for task in tasks {
            task.await.unwrap();
        }
        // Other tests may hold permits too, so fewer may have run at once
        let most = most.load(Ordering::SeqCst);
        assert!((1..=MAX_CONCURRENT).contains(&most), "{most} at once");
    }
}
