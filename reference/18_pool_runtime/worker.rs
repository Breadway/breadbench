#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub cost: u32,
    pub priority: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worker {
    pub index: usize,
    pub load: u32,
    pub done: usize,
}

impl Worker {
    pub fn new(index: usize) -> Worker {
        Worker {
            index,
            load: 0,
            done: 0,
        }
    }

    pub fn take(&mut self, job: &Job) -> JobState {
        self.load = self.load.saturating_add(job.cost);
        self.done += 1;
        JobState::Running
    }

    pub fn finish(&mut self, cost: u32) {
        self.load = self.load.saturating_sub(cost);
    }
}
