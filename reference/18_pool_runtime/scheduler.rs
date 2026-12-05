use crate::worker::{Job, Worker};

#[derive(Debug, Default)]
pub struct Scheduler {
    workers: Vec<Worker>,
    capacity: usize,
    pending: Vec<Job>,
    next_id: u64,
}

impl Scheduler {
    pub fn new(workers: usize, capacity: usize) -> Scheduler {
        Scheduler {
            workers: (0..workers).map(Worker::new).collect(),
            capacity,
            pending: Vec::new(),
            next_id: 1,
        }
    }

    pub fn submit(&mut self, mut job: Job) -> Result<u64, Job> {
        if self.pending.len() >= self.capacity {
            return Err(job);
        }
        job.id = self.next_id;
        self.next_id += 1;
        let id = job.id;
        self.pending.push(job);
        Ok(id)
    }

    /// Highest priority, then lowest cost, then oldest id.
    fn next_job(&self) -> Option<usize> {
        self.pending
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                b.priority
                    .cmp(&a.priority)
                    .then(a.cost.cmp(&b.cost))
                    .then(a.id.cmp(&b.id))
            })
            .map(|(i, _)| i)
    }

    /// Least loaded worker, ties to the lowest index.
    fn pick_worker(&self) -> Option<usize> {
        self.workers
            .iter()
            .enumerate()
            .min_by_key(|(_, w)| w.load)
            .map(|(i, _)| i)
    }

    pub fn run_next(&mut self) -> Option<(u64, usize, u32)> {
        let ji = self.next_job()?;
        let wi = self.pick_worker()?;
        let job = self.pending.remove(ji);
        self.workers[wi].take(&job);
        Some((job.id, wi, job.cost))
    }

    pub fn finish(&mut self, worker: usize, cost: u32) -> bool {
        if let Some(w) = self.workers.get_mut(worker) {
            w.finish(cost);
            true
        } else {
            false
        }
    }

    pub fn loads(&self) -> Vec<u32> {
        self.workers.iter().map(|w| w.load).collect()
    }

    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}
