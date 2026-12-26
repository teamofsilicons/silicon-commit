//! One question to another service, asked once for everybody who needs the answer right now.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Mutex, PoisonError},
};

use futures_util::{
    FutureExt as _,
    future::{BoxFuture, WeakShared},
};
use sha2::{Digest as _, Sha256};

/// Questions whose answers are on their way.
///
/// A page makes several read requests at once, and each needs to know whether the same sign-in is
/// still good. They share one question. Nothing is remembered: whoever comes after the answer,
/// whatever it was, asks again. The question goes on while anybody still waits for it, and is
/// dropped with the last one.
pub(crate) struct InFlight<T> {
    asking: Mutex<HashMap<[u8; 32], WeakShared<BoxFuture<'static, T>>>>,
}

impl<T> Default for InFlight<T> {
    fn default() -> Self {
        Self {
            asking: Mutex::new(HashMap::new()),
        }
    }
}

impl<T: Clone + Send + Sync + 'static> InFlight<T> {
    /// The answer to the question that is already on its way for `token`, or to `question`.
    pub(crate) async fn ask(
        &self,
        token: &str,
        question: impl Future<Output = T> + Send + 'static,
    ) -> T {
        let answer = {
            let mut asking = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
            asking.retain(|_, asked| asked.upgrade().is_some_and(|asked| asked.peek().is_none()));
            let key = Sha256::digest(token.as_bytes()).into();
            if let Some(asked) = asking.get(&key).and_then(WeakShared::upgrade) {
                asked
            } else {
                let asked = question.boxed().shared();
                if let Some(weak) = asked.downgrade() {
                    asking.insert(key, weak);
                }
                asked
            }
        };
        answer.await
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use tokio::{sync::Semaphore, task::yield_now};

    use super::InFlight;

    struct Service {
        questions: InFlight<usize>,
        asked: Arc<AtomicUsize>,
        answers: Arc<Semaphore>,
    }

    impl Service {
        fn start() -> Arc<Self> {
            Arc::new(Self {
                questions: InFlight::default(),
                asked: Arc::default(),
                answers: Arc::new(Semaphore::new(0)),
            })
        }

        /// Answers with how many questions were asked until then.
        async fn ask(self: Arc<Self>, token: &'static str) -> usize {
            let (asked, answers) = (Arc::clone(&self.asked), Arc::clone(&self.answers));
            self.questions
                .ask(token, async move {
                    let number = asked.fetch_add(1, Ordering::SeqCst) + 1;
                    if let Ok(permit) = answers.acquire().await {
                        permit.forget();
                    }
                    number
                })
                .await
        }
    }

    async fn settle() {
        for _ in 0..20 {
            yield_now().await;
        }
    }

    #[tokio::test]
    async fn everybody_who_waits_shares_one_question_and_the_next_one_asks_again() {
        let service = Service::start();
        let waiting: Vec<_> = (0..10)
            .map(|_| tokio::spawn(Arc::clone(&service).ask("a")))
            .collect();
        settle().await;
        assert_eq!(service.asked.load(Ordering::SeqCst), 1);
        service.answers.add_permits(1);
        for answer in waiting {
            assert_eq!(answer.await.ok(), Some(1));
        }
        service.answers.add_permits(1);
        assert_eq!(Arc::clone(&service).ask("a").await, 2);
    }

    #[tokio::test]
    async fn different_sign_ins_never_share() {
        let service = Service::start();
        let one = tokio::spawn(Arc::clone(&service).ask("a"));
        let other = tokio::spawn(Arc::clone(&service).ask("b"));
        settle().await;
        assert_eq!(service.asked.load(Ordering::SeqCst), 2);
        service.answers.add_permits(2);
        assert_ne!(one.await.ok(), other.await.ok());
    }

    #[tokio::test]
    async fn who_leaves_does_not_take_the_answer_from_the_others() {
        let service = Service::start();
        let first = tokio::spawn(Arc::clone(&service).ask("a"));
        settle().await;
        let second = tokio::spawn(Arc::clone(&service).ask("a"));
        settle().await;
        first.abort();
        assert!(first.await.is_err());
        service.answers.add_permits(1);
        let answer = tokio::time::timeout(Duration::from_secs(5), second).await;
        assert_eq!(answer.ok().and_then(Result::ok), Some(1));
        assert_eq!(service.asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_question_nobody_waits_for_is_never_joined() {
        let service = Service::start();
        let only = tokio::spawn(Arc::clone(&service).ask("a"));
        settle().await;
        only.abort();
        assert!(only.await.is_err());
        service.answers.add_permits(1);
        assert_eq!(Arc::clone(&service).ask("a").await, 2);
    }
}
