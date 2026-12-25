//! Questions asked with a key. Such a question goes on when its caller stops
//! waiting, so that a client with little patience picks the answer up by
//! asking again with the key (ahjo-k1dq.8). Kept in memory: a restart forgets
//! them.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahjo_core::Error;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout};

/// How long one call waits: a client gives up at 45 s or later.
pub const WAIT: Duration = Duration::from_secs(25);
/// How long a question goes on with nobody waiting for it.
const ALONE: Duration = Duration::from_secs(2 * 60);
/// How long an answer is kept, unless [`MOST`] others need its room.
const KEPT: Duration = Duration::from_secs(60 * 60);
/// The most questions kept at once, running ones included.
const MOST: usize = 256;
/// The longest key, in bytes.
const LONGEST: usize = 200;

/// The chat that asked, or none for an agent of the user's own, and its key.
pub type Key = (Option<String>, String);

type Outcome<T> = Option<(Instant, Result<T, Error>)>;

struct Run<T> {
    question: String,
    outcome: watch::Receiver<Outcome<T>>,
    /// How many callers wait for it.
    waiting: Arc<watch::Sender<usize>>,
    task: AbortHandle,
}

type Runs<T> = Arc<Mutex<HashMap<Key, Run<T>>>>;

pub struct Keyed<T> {
    runs: Runs<T>,
}

impl<T> Default for Keyed<T> {
    fn default() -> Keyed<T> {
        Keyed {
            runs: Runs::default(),
        }
    }
}

/// One caller that waits, until it is dropped.
struct Waiter(Arc<watch::Sender<usize>>);

impl Waiter {
    fn of(waiting: &Arc<watch::Sender<usize>>) -> Waiter {
        waiting.send_modify(|count| *count += 1);
        Waiter(waiting.clone())
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl<T: Clone + Send + Sync + 'static> Keyed<T> {
    /// What `work` answers to `question`, begun once for each key; None when
    /// it still runs after [`WAIT`].
    pub async fn ask<F>(&self, key: Key, question: &str, work: F) -> Result<Option<T>, Error>
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let bad = |message: String| Error::new("bad_request", message);
        if key.1.is_empty() || key.1.len() > LONGEST {
            return Err(bad(format!("a key has from 1 to {LONGEST} bytes")));
        }
        let (mut outcome, waiter) = {
            let mut runs = self.runs.lock().unwrap();
            runs.retain(|_, run| {
                let answered = run.outcome.borrow().as_ref().map(|(at, _)| *at);
                answered.is_none_or(|at| at.elapsed() < KEPT)
            });
            if let Some(run) = runs.get(&key) {
                if run.question != question {
                    return Err(bad(format!(
                        "the key {} was used for another question; use a new one",
                        key.1
                    )));
                }
                (run.outcome.clone(), Waiter::of(&run.waiting))
            } else {
                make_room(&mut runs)?;
                self.begin(&mut runs, &key, question, work)
            }
        };
        let answered = match timeout(WAIT, outcome.wait_for(Option::is_some)).await {
            Err(_) => return Ok(None),
            Ok(Ok(outcome)) => outcome.clone().expect("waited for an answer").1,
            Ok(Err(_)) => Err(Error::new("cancelled", "the question was cancelled")),
        };
        if answered.is_err() {
            // Told to those who wait now: asking again tries again.
            let mut runs = self.runs.lock().unwrap();
            if (runs.get(&key)).is_some_and(|run| Arc::ptr_eq(&run.waiting, &waiter.0)) {
                runs.remove(&key);
            }
        }
        answered.map(Some)
    }

    fn begin<F>(
        &self,
        runs: &mut HashMap<Key, Run<T>>,
        key: &Key,
        question: &str,
        work: F,
    ) -> (watch::Receiver<Outcome<T>>, Waiter)
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let (tell, outcome) = watch::channel(None);
        let waiting = Arc::new(watch::Sender::new(0));
        let waiter = Waiter::of(&waiting);
        let left = left_alone(self.runs.clone(), key.clone(), waiting.subscribe());
        let all = self.runs.clone();
        let task = tokio::spawn(async move {
            tokio::select! {
                answer = work => {
                    // Under the lock, so a cancel sees the answer or ends the
                    // run, and never forgets an answer that came.
                    let _runs = all.lock().unwrap();
                    tell.send_replace(Some((Instant::now(), answer)));
                }
                () = left => {}
            }
        });
        let run = Run {
            question: question.to_owned(),
            outcome: outcome.clone(),
            waiting,
            task: task.abort_handle(),
        };
        runs.insert(key.clone(), run);
        (outcome, waiter)
    }

    /// Ends the run of `question` under `key`, for everybody who waits. One
    /// that has its answer keeps it. A cancel that overtakes its own call
    /// finds no run: that one ends as any that nobody waits for.
    pub fn cancel(&self, key: &Key, question: &str) {
        let mut runs = self.runs.lock().unwrap();
        let runs_now = |run: &Run<T>| run.question == question && run.outcome.borrow().is_none();
        if runs.get(key).is_some_and(runs_now)
            && let Some(run) = runs.remove(key)
        {
            run.task.abort();
        }
    }
}

/// Lets the oldest answer go when there are [`MOST`].
fn make_room<T>(runs: &mut HashMap<Key, Run<T>>) -> Result<(), Error> {
    if runs.len() < MOST {
        return Ok(());
    }
    let answered = |run: &Run<T>| run.outcome.borrow().as_ref().map(|(at, _)| *at);
    let oldest = (runs.iter())
        .filter_map(|(key, run)| Some((answered(run)?, key)))
        .min_by_key(|(at, _)| *at)
        .map(|(_, key)| key.clone());
    let Some(oldest) = oldest else {
        let message = format!("{MOST} questions are being answered; try again in a minute");
        return Err(Error::new("busy", message));
    };
    runs.remove(&oldest);
    Ok(())
}

/// Returns once nobody has waited for [`ALONE`], and forgets the run.
async fn left_alone<T>(runs: Runs<T>, key: Key, mut waiting: watch::Receiver<usize>) {
    loop {
        if waiting.wait_for(|count| *count == 0).await.is_err() {
            return;
        }
        if timeout(ALONE, waiting.wait_for(|count| *count > 0))
            .await
            .is_err()
        {
            // A caller joins under the same lock, so none can come between.
            let mut runs = runs.lock().unwrap();
            if *waiting.borrow() == 0 {
                runs.remove(&key);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// How many runs began, and how many were dropped before their end.
    #[derive(Default)]
    struct Seen {
        begun: AtomicUsize,
        ended: AtomicUsize,
    }

    struct Cut(Arc<Seen>, bool);

    impl Drop for Cut {
        fn drop(&mut self) {
            self.0
                .ended
                .fetch_add(usize::from(!self.1), Ordering::SeqCst);
        }
    }

    fn takes(
        seen: &Arc<Seen>,
        seconds: u64,
        answer: Result<&'static str, Error>,
    ) -> impl Future<Output = Result<&'static str, Error>> + Send + 'static {
        let seen = seen.clone();
        async move {
            seen.begun.fetch_add(1, Ordering::SeqCst);
            let mut cut = Cut(seen, false);
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            cut.1 = true;
            answer
        }
    }

    fn key(name: &str) -> Key {
        (None, name.to_owned())
    }

    fn counts(seen: &Seen) -> (usize, usize) {
        let read = |count: &AtomicUsize| count.load(Ordering::SeqCst);
        (read(&seen.begun), read(&seen.ended))
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_answer_is_picked_up_with_its_key_for_an_hour() {
        let (asked, seen) = (Keyed::default(), Arc::<Seen>::default());
        let ask =
            |question: &'static str| asked.ask(key("a"), question, takes(&seen, 60, Ok("oak")));
        assert_eq!(ask("which wood").await, Ok(None));
        assert_eq!(ask("which wood").await, Ok(None));
        // Another question is refused, while it runs and after.
        assert_eq!(ask("which rope").await.unwrap_err().code, "bad_request");
        assert_eq!(ask("which wood").await, Ok(Some("oak")));
        tokio::time::sleep(KEPT - Duration::from_secs(30)).await;
        assert_eq!(ask("which wood").await, Ok(Some("oak")));
        assert_eq!(ask("which rope").await.unwrap_err().code, "bad_request");
        assert_eq!(counts(&seen), (1, 0));
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(ask("which wood").await, Ok(None));
        assert_eq!(counts(&seen), (2, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_left_alone_ends_after_two_minutes_and_not_before() {
        let (asked, seen) = (Keyed::default(), Arc::<Seen>::default());
        let ask = || asked.ask(key("a"), "which wood", takes(&seen, 1000, Ok("oak")));
        // One caller hangs up, one is told that it runs.
        assert!(timeout(Duration::from_secs(1), ask()).await.is_err());
        tokio::time::sleep(ALONE - Duration::from_secs(1)).await;
        assert_eq!(ask().await, Ok(None));
        tokio::time::sleep(ALONE - Duration::from_secs(1)).await;
        assert_eq!(counts(&seen), (1, 0));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(counts(&seen), (1, 1));
        assert_eq!(ask().await, Ok(None));
        assert_eq!(counts(&seen), (2, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancel_ends_it_at_once_and_a_failure_is_told_once() {
        let (asked, seen) = (Keyed::default(), Arc::<Seen>::default());
        let ask = |answer| asked.ask(key("a"), "which wood", takes(&seen, 10, answer));
        let (told, ()) = tokio::join!(ask(Ok("oak")), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            // Neither another key nor another question is this one.
            asked.cancel(&key("b"), "which wood");
            asked.cancel(&key("a"), "which rope");
            tokio::task::yield_now().await;
            assert_eq!(counts(&seen), (1, 0));
            asked.cancel(&key("a"), "which wood");
        });
        assert_eq!(told.unwrap_err().code, "cancelled");
        assert_eq!(counts(&seen), (1, 1));

        let failed = Err(Error::new("agent_failed", "signed out"));
        assert_eq!(ask(failed).await.unwrap_err().code, "agent_failed");
        assert_eq!(ask(Ok("oak")).await, Ok(Some("oak")));
        // An answer outlives a cancel that comes late.
        asked.cancel(&key("a"), "which wood");
        assert_eq!(ask(Ok("elm")).await, Ok(Some("oak")));
        // Another tool set's key is its own.
        let other = (Some("chat".to_owned()), "a".to_owned());
        let answer = asked.ask(other, "which rope", takes(&seen, 1, Ok("hemp")));
        assert_eq!(answer.await, Ok(Some("hemp")));
    }
}
