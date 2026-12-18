//! The reading as it is kept between calls: answered again for an hour,
//! read anew at most once a minute however often `fresh` is asked, and
//! never waited behind. While a new reading is taken, every other caller
//! is answered the kept one at once; only a caller with nothing kept to be
//! answered joins the reading under way. A reading runs to its end in a
//! task of its own, whoever stops waiting for it.
//!
//! Each reading is kept with the key it was taken under (the private
//! roots): one under another key than the caller's is never answered or
//! joined, and a new one is taken at once.

use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};

/// How long a reading is answered again before it is read anew.
pub const KEEP: Duration = Duration::from_secs(3600);
/// The youngest a reading is read anew, even when asked for fresh: a
/// connector's chat can ask as often as it likes, and npm and the tools
/// are run only this often.
pub const FLOOR: Duration = Duration::from_secs(60);

type Reading<T> = Shared<BoxFuture<'static, Option<(Instant, T)>>>;

pub(crate) struct Kept<K, T> {
    state: Mutex<State<K, T>>,
}

struct State<K, T> {
    /// The last reading to end, its key and the number it was started as.
    kept: Option<(Instant, K, T, u64)>,
    /// The reading under way, its key and number.
    reading: Option<(K, Reading<T>, u64)>,
    /// How many readings were started.
    started: u64,
}

/// An answer: the reading, when it was taken, and why a fresh one was not.
#[derive(Debug, PartialEq)]
pub(crate) struct Got<T> {
    pub value: T,
    pub at: Instant,
    /// Why a fresh reading was asked for and not taken.
    pub fresh_refused: Option<String>,
    /// Whether a newer reading is being taken as this one is answered.
    pub is_reading_again: bool,
}

impl<K, T> Kept<K, T>
where
    K: Clone + PartialEq + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
{
    pub(crate) fn new() -> Arc<Kept<K, T>> {
        Arc::new(Kept {
            state: Mutex::new(State {
                kept: None,
                reading: None,
                started: 0,
            }),
        })
    }

    /// The reading for a caller at `now` under `key` who asks `fresh` or
    /// not; `read` takes a new one when one is due. `None` only when the
    /// reading itself failed (its task panicked) and nothing was kept.
    pub(crate) async fn get<F, Fut>(
        self: &Arc<Self>,
        fresh: bool,
        now: Instant,
        key: &K,
        read: F,
    ) -> Option<Got<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let reading = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let is_reading_again = state.reading.as_ref().is_some_and(|(k, _, _)| k == key);
            if let Some((at, _, value, _)) = state.kept.as_ref().filter(|(_, k, _, _)| k == key) {
                let age = now.saturating_duration_since(*at);
                let answer = |fresh_refused: Option<String>| {
                    Some(Got {
                        value: value.clone(),
                        at: *at,
                        fresh_refused,
                        is_reading_again,
                    })
                };
                if fresh && age < FLOOR {
                    return answer(Some(format!(
                        "this reading is {} s old, and a fresh one is taken at most once a minute",
                        age.as_secs()
                    )));
                }
                // Due, or asked fresh, while one is under way: this caller
                // does not wait behind it.
                if is_reading_again {
                    return answer(
                        fresh.then(|| "a new reading is being taken now; ask again shortly".into()),
                    );
                }
                if !fresh && age < KEEP {
                    return answer(None);
                }
            }
            match &state.reading {
                Some((k, reading, _)) if k == key => reading.clone(),
                _ => self.start(&mut state, now, key, read),
            }
        };
        reading.await.map(|(at, value)| Got {
            value,
            at,
            fresh_refused: None,
            is_reading_again: false,
        })
    }

    /// The kept reading taken under `key` and when it was taken, without
    /// starting one.
    pub(crate) fn peek(&self, key: &K) -> Option<(Instant, T)> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .kept
            .as_ref()
            .filter(|(_, k, _, _)| k == key)
            .map(|(at, _, value, _)| (*at, value.clone()))
    }

    /// Starts a reading taken at `now` under `key`, kept when it ends
    /// unless a later-started one has ended first.
    fn start<F, Fut>(
        self: &Arc<Self>,
        state: &mut State<K, T>,
        now: Instant,
        key: &K,
        read: F,
    ) -> Reading<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        state.started += 1;
        let number = state.started;
        let kept = self.clone();
        let reading = read();
        let own = key.clone();
        let task = tokio::spawn(async move {
            let value = reading.await;
            let mut state = kept.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.kept.as_ref().is_none_or(|(_, _, _, n)| *n < number) {
                state.kept = Some((now, own, value.clone(), number));
            }
            if state.reading.as_ref().is_some_and(|(_, _, n)| *n == number) {
                state.reading = None;
            }
            (now, value)
        });
        let shared = async move { task.await.ok() }.boxed().shared();
        state.reading = Some((key.clone(), shared.clone(), number));
        shared
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A reading that counts itself and ends when `go` is sent.
    fn reading(
        count: &Arc<AtomicUsize>,
        value: u32,
    ) -> (
        tokio::sync::oneshot::Sender<()>,
        impl FnOnce() -> BoxFuture<'static, u32> + use<>,
    ) {
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let count = count.clone();
        (go, move || {
            count.fetch_add(1, Ordering::SeqCst);
            async move {
                let _ = wait.await;
                value
            }
            .boxed()
        })
    }

    fn done(value: u32) -> impl FnOnce() -> BoxFuture<'static, u32> {
        move || async move { value }.boxed()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn callers_share_one_reading_and_none_waits_behind_another() {
        let kept = Kept::<(), u32>::new();
        let count = Arc::new(AtomicUsize::new(0));
        let start = Instant::now();

        // Nothing kept: two callers at once share one reading.
        let (go, read) = reading(&count, 1);
        let first = tokio::spawn({
            let kept = kept.clone();
            async move { kept.get(false, start, &(), read).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let joined = tokio::spawn({
            let kept = kept.clone();
            async move { kept.get(false, start, &(), done(99)).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        go.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap().value, 1);
        assert_eq!(joined.await.unwrap().unwrap().value, 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);

        // Within the hour it is answered again, unread.
        let later = start + Duration::from_secs(600);
        let again = kept.get(false, later, &(), done(2)).await.unwrap();
        assert_eq!(
            (again.value, again.at, again.fresh_refused),
            (1, start, None)
        );

        // Fresh within the minute: refused, and said.
        let soon = start + Duration::from_secs(20);
        let refused = kept.get(true, soon, &(), done(3)).await.unwrap();
        assert_eq!(refused.value, 1);
        assert!(refused.fresh_refused.unwrap().contains("20 s old"));

        // Fresh after the minute: that caller waits for its reading, and
        // one asking meanwhile, even past the hour, is answered the kept
        // one at once.
        let (go, read) = reading(&count, 4);
        let fresh_at = start + Duration::from_secs(90);
        let fresh = tokio::spawn({
            let kept = kept.clone();
            async move { kept.get(true, fresh_at, &(), read).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let past_the_hour = start + KEEP + Duration::from_secs(1);
        let meanwhile = tokio::time::timeout(
            Duration::from_secs(1),
            kept.get(false, past_the_hour, &(), done(98)),
        )
        .await
        .expect("answered without waiting")
        .unwrap();
        assert_eq!((meanwhile.value, meanwhile.is_reading_again), (1, true));
        let fresh_too = kept.get(true, past_the_hour, &(), done(97)).await.unwrap();
        assert_eq!(fresh_too.value, 1);
        assert!(fresh_too.fresh_refused.unwrap().contains("being taken"));
        go.send(()).unwrap();
        let fresh = fresh.await.unwrap().unwrap();
        assert_eq!((fresh.value, fresh.at), (4, fresh_at));
        assert_eq!(count.load(Ordering::SeqCst), 2);

        // A reading whose caller stopped waiting still lands.
        let (go, read) = reading(&count, 5);
        let due = fresh_at + KEEP;
        let gave_up =
            tokio::time::timeout(Duration::from_millis(50), kept.get(false, due, &(), read)).await;
        assert!(gave_up.is_err());
        go.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let landed = kept.get(false, due, &(), done(96)).await.unwrap();
        assert_eq!(landed.value, 5);
    }

    /// A reading under another key is neither answered nor joined, nor
    /// peeked; one under the caller's is taken at once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_reading_under_another_key_is_never_answered() {
        let kept = Kept::<u8, u32>::new();
        let count = Arc::new(AtomicUsize::new(0));
        let start = Instant::now();
        assert_eq!(kept.get(false, start, &1, done(1)).await.unwrap().value, 1);
        assert_eq!(kept.peek(&1).map(|(_, v)| v), Some(1));
        assert_eq!(kept.peek(&2), None);

        // Under key 2, within the minute, asked not fresh: read anew.
        let (go, read) = reading(&count, 2);
        let soon = start + Duration::from_secs(5);
        let under_two = tokio::spawn({
            let kept = kept.clone();
            async move { kept.get(false, soon, &2, read).await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Key 1 meanwhile has its own kept one at once.
        let one = kept.get(false, soon, &1, done(9)).await.unwrap();
        assert_eq!((one.value, one.is_reading_again), (1, false));
        go.send(()).unwrap();
        assert_eq!(under_two.await.unwrap().unwrap().value, 2);
        assert_eq!(kept.peek(&1), None);
        assert_eq!(kept.peek(&2).map(|(_, v)| v), Some(2));
    }
}
