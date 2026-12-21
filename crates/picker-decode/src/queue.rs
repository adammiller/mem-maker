//! The background warming queue.
//!
//! Warming a year of previews is a long job that the user is allowed to interrupt by scrolling, so
//! the queue is ordered rather than FIFO: what is on screen goes first, what was scrolled past can
//! be dropped, and everything else waits its turn. Keeping it a plain data structure (rather than
//! baking threads into it) is what lets the ordering be tested without timing.

use crate::PreviewSize;

/// Lower runs first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Something the user is looking at right now.
    Visible,
    /// Background warming.
    Warm,
}

/// One queued preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub photo_id: i64,
    pub size: PreviewSize,
    pub priority: Priority,
    /// Insertion order, so jobs of equal priority run oldest first.
    pub seq: u64,
}

/// A priority queue of previews to produce.
#[derive(Debug, Default)]
pub struct WarmingQueue {
    jobs: Vec<Job>,
    next_seq: u64,
}

impl WarmingQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a preview. Queueing one that is already pending only raises its priority, so a photo
    /// scrolled into view does not end up processed twice.
    pub fn push(&mut self, photo_id: i64, size: PreviewSize, priority: Priority) {
        if let Some(job) = self
            .jobs
            .iter_mut()
            .find(|job| job.photo_id == photo_id && job.size == size)
        {
            job.priority = job.priority.min(priority);
            return;
        }
        self.jobs.push(Job {
            photo_id,
            size,
            priority,
            seq: self.next_seq,
        });
        self.next_seq += 1;
    }

    /// Change the priority of a queued preview. Returns false when it is not queued.
    pub fn reprioritise(&mut self, photo_id: i64, size: PreviewSize, priority: Priority) -> bool {
        match self
            .jobs
            .iter_mut()
            .find(|job| job.photo_id == photo_id && job.size == size)
        {
            Some(job) => {
                job.priority = priority;
                true
            }
            None => false,
        }
    }

    /// Drop every queued preview for a photo, for rows scrolled out of view. Returns how many.
    pub fn cancel(&mut self, photo_id: i64) -> usize {
        let before = self.jobs.len();
        self.jobs.retain(|job| job.photo_id != photo_id);
        before - self.jobs.len()
    }

    /// The next job: visible first, then oldest first.
    pub fn pop(&mut self) -> Option<Job> {
        let index = self
            .jobs
            .iter()
            .enumerate()
            .min_by_key(|(_, job)| (job.priority, job.seq))
            .map(|(index, _)| index)?;
        Some(self.jobs.swap_remove(index))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}
