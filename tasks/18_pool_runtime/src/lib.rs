pub mod config;
pub mod scheduler;
pub mod worker;

pub use config::{ConfigError, PoolConfig};
pub use scheduler::Scheduler;
pub use worker::{Job, JobState, Worker};

#[derive(Debug)]
pub struct Pool {
    sched: Scheduler,
    completed: usize,
}

impl Pool {
    pub fn new(cfg: PoolConfig) -> Pool {
        Pool {
            sched: Scheduler::new(cfg.workers, cfg.capacity),
            completed: 0,
        }
    }

    pub fn submit(&mut self, cost: u32, priority: u8) -> Option<u64> {
        self.sched
            .submit(Job {
                id: 0,
                cost,
                priority,
            })
            .ok()
    }

    pub fn step(&mut self) -> Option<(u64, usize, u32)> {
        let (id, worker) = self.sched.run_next()?;
        Some((id, worker, 0))
    }

    pub fn finish(&mut self, worker: usize, cost: u32) {
        if self.sched.finish(worker, cost) {
            self.completed += 1;
        }
    }

    pub fn loads(&self) -> Vec<u32> {
        self.sched.loads()
    }

    pub fn pending(&self) -> usize {
        self.sched.pending()
    }

    pub fn completed(&self) -> usize {
        self.completed
    }
}
