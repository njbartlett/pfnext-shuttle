//! Password hashing and verification (Argon2, via password-auth), kept off the
//! async worker threads.
//!
//! Each hash or check takes about 20 ms of CPU and allocates the 19 MiB Argon2
//! memory block. The work runs on WORKERS dedicated threads that live as long
//! as the process; more requests at once queue for them.
//!
//! Why dedicated threads: glibc gives each thread its own malloc arena, and
//! after the first large free it raises its mmap and trim thresholds, so an
//! arena that has held an Argon2 block keeps those 19 MiB resident for good.
//! Run on async workers or on Tokio's blocking pool, whose threads come and go,
//! the blocks spread over ever more arenas (up to 8 per CPU): in production
//! 18 arenas held 350 MB of a 512 MB instance. With two long-lived threads at
//! most two arenas ever hold a block. The Dockerfile also fixes
//! MALLOC_MMAP_THRESHOLD_, so that blocks this large are returned to the OS
//! when freed in any case.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use base64::{prelude::BASE64_STANDARD_NO_PAD, Engine};
use rand::{thread_rng, RngCore};
use tokio::sync::oneshot;

const WORKERS: usize = 2;

type Job = Box<dyn FnOnce() + Send>;

lazy_static::lazy_static! {
    /// The queue the worker threads take jobs from; they start on first use
    static ref JOBS: Mutex<Sender<Job>> = Mutex::new(start_workers());

    /// The hash of a random password, checked when there is no real one to
    /// check, so that the answer takes as long either way
    static ref DUMMY_HASH: String = password_auth::generate_hash({
        let mut bytes = [0u8; 32];
        thread_rng().fill_bytes(&mut bytes);
        BASE64_STANDARD_NO_PAD.encode(bytes)
    });
}

fn start_workers() -> Sender<Job> {
    let (sender, receiver) = channel::<Job>();
    let receiver = Arc::new(Mutex::new(receiver));
    for n in 0..WORKERS {
        let receiver = receiver.clone();
        std::thread::Builder::new()
            .name(format!("password-hashing-{n}"))
            .spawn(move || work(&receiver))
            .expect("Failed to start a password hashing thread");
    }
    sender
}

fn work(receiver: &Mutex<Receiver<Job>>) {
    loop {
        // The lock is held only while waiting for the next job, not while
        // running it, so the other worker can take the one after
        let job = receiver.lock().unwrap_or_else(|e| e.into_inner()).recv();
        match job {
            Ok(job) => job(),
            Err(_) => return,
        }
    }
}

/// Runs `f` on a hashing thread and waits for its result
async fn run<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (reply, result) = oneshot::channel();
    let job: Job = Box::new(move || {
        let _ = reply.send(f());
    });
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
        .send(job)
        .expect("password hashing threads have stopped");
    result.await.expect("password hashing panicked")
}

/// A new hash of `password`, to store
pub async fn hash(password: &str) -> String {
    let password = password.to_string();
    run(move || password_auth::generate_hash(password)).await
}

/// Whether `password` matches the stored `hash`
pub async fn verify(password: &str, hash: &str) -> bool {
    let (password, hash) = (password.to_string(), hash.to_string());
    run(move || password_auth::verify_password(password, &hash).is_ok()).await
}

/// Checks `password` against a throwaway hash, taking as long as `verify`
pub async fn verify_dummy(password: &str) {
    let password = password.to_string();
    run(move || { let _ = password_auth::verify_password(password, &DUMMY_HASH); }).await
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
    async fn test_runs_on_the_same_few_threads() {
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads = Arc::new(Mutex::new(HashSet::new()));
        let tasks: Vec<_> = (0..12).map(|_| {
            let (running, most, threads) = (running.clone(), most.clone(), threads.clone());
            tokio::spawn(run(move || {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                threads.lock().unwrap().insert(std::thread::current().id());
                std::thread::sleep(std::time::Duration::from_millis(20));
                running.fetch_sub(1, Ordering::SeqCst);
            }))
        }).collect();
        for task in tasks {
            task.await.unwrap();
        }
        // Other tests share the workers, so fewer may have run at once
        let most = most.load(Ordering::SeqCst);
        assert!((1..=WORKERS).contains(&most), "{most} at once");
        let threads = threads.lock().unwrap().len();
        assert!((1..=WORKERS).contains(&threads), "{threads} threads");
    }
}
