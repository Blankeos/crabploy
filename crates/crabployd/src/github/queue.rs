//! One line of GitHub work per app and environment (ADR 0037). Work for a key runs one at a
//! time; while it runs, at most one more waits, and a newer delivery replaces the waiting one
//! (pushes A, B and C in a row: A deploys, then C; B never). Builds still take the
//! server's single build slot in turn, like any deploy.

use std::collections::{HashMap, HashSet};

#[derive(Debug)]
pub struct Queue<J> {
    waiting: HashMap<String, J>,
    running: HashSet<String>,
}

impl<J> Default for Queue<J> {
    fn default() -> Self {
        Self {
            waiting: HashMap::new(),
            running: HashSet::new(),
        }
    }
}

/// What [`Queue::offer`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Offered<J> {
    /// Nothing ran for the key: start a worker with this job (it is running from now on, so a
    /// delivery right behind it waits instead of replacing it). Then [`Queue::next`].
    Start(J),
    /// A worker is busy; the job waits. `replaced` is the waiting job it superseded.
    Queued { replaced: Option<J> },
}

impl<J> Queue<J> {
    pub fn offer(&mut self, key: &str, job: J) -> Offered<J> {
        if self.running.insert(key.to_owned()) {
            Offered::Start(job)
        } else {
            Offered::Queued {
                replaced: self.waiting.insert(key.to_owned(), job),
            }
        }
    }

    /// The next job for a worker of `key`; `None` ends the worker (the key is idle again).
    pub fn next(&mut self, key: &str) -> Option<J> {
        match self.waiting.remove(key) {
            Some(j) => Some(j),
            None => {
                self.running.remove(key);
                None
            }
        }
    }

    #[cfg(test)]
    fn busy(&self, key: &str) -> bool {
        self.running.contains(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_push_replaces_the_one_waiting_and_the_running_one_finishes() {
        let mut q = Queue::default();
        // A starts at once: B, right behind it, cannot replace it
        assert_eq!(q.offer("shop#production", "A"), Offered::Start("A"));
        // B and C arrive while A deploys: C supersedes B
        assert_eq!(
            q.offer("shop#production", "B"),
            Offered::Queued { replaced: None }
        );
        assert_eq!(
            q.offer("shop#production", "C"),
            Offered::Queued {
                replaced: Some("B")
            }
        );
        assert_eq!(q.next("shop#production"), Some("C"));
        assert_eq!(q.next("shop#production"), None, "the worker stops");
        assert!(!q.busy("shop#production"));
        assert_eq!(
            q.offer("shop#production", "D"),
            Offered::Start("D"),
            "a new worker starts"
        );
    }

    #[test]
    fn production_and_each_preview_queue_apart() {
        let mut q = Queue::default();
        assert_eq!(q.offer("shop#production", 1), Offered::Start(1));
        assert_eq!(q.offer("shop#pr-1", 2), Offered::Start(2));
        assert_eq!(q.offer("docs#production", 3), Offered::Start(3));
        assert_eq!(q.offer("shop#pr-1", 4), Offered::Queued { replaced: None });
        assert_eq!(q.next("shop#pr-1"), Some(4));
        assert_eq!(q.next("shop#production"), None);
    }
}
