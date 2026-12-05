use crate::branch::Branch;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Todo,
    Doing,
    Review,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub id: u64,
    pub status: Status,
    pub branch: Option<Branch>,
    pub pr: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionError {
    NotAllowed { from: Status, to: Status },
    NoBranch,
    NoPr,
    PrNotLinked(u64),
}

impl Issue {
    pub fn new(_id: u64) -> Issue {
        todo!()
    }

    pub fn start(&mut self, _branch: Branch) -> Result<(), TransitionError> {
        todo!()
    }

    pub fn open_pr(&mut self, _pr: u64) -> Result<(), TransitionError> {
        todo!()
    }

    pub fn request_changes(&mut self) -> Result<(), TransitionError> {
        todo!()
    }

    pub fn complete(&mut self, _pr: u64) -> Result<(), TransitionError> {
        todo!()
    }
}
