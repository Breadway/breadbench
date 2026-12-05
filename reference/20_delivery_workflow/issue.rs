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
    pub fn new(id: u64) -> Issue {
        Issue {
            id,
            status: Status::Todo,
            branch: None,
            pr: None,
        }
    }

    fn require(&mut self, from: Status, to: Status) -> Result<(), TransitionError> {
        if self.status != from {
            return Err(TransitionError::NotAllowed {
                from: self.status,
                to,
            });
        }
        self.status = to;
        Ok(())
    }

    pub fn start(&mut self, branch: Branch) -> Result<(), TransitionError> {
        self.require(Status::Todo, Status::Doing)?;
        self.branch = Some(branch);
        Ok(())
    }

    pub fn open_pr(&mut self, pr: u64) -> Result<(), TransitionError> {
        if self.branch.is_none() {
            return Err(TransitionError::NoBranch);
        }
        self.require(Status::Doing, Status::Review)?;
        self.pr = Some(pr);
        Ok(())
    }

    pub fn request_changes(&mut self) -> Result<(), TransitionError> {
        self.require(Status::Review, Status::Doing)
    }

    pub fn complete(&mut self, pr: u64) -> Result<(), TransitionError> {
        match self.pr {
            Some(linked) if linked == pr => {}
            Some(linked) => return Err(TransitionError::PrNotLinked(linked)),
            None => return Err(TransitionError::NoPr),
        }
        self.require(Status::Review, Status::Done)
    }
}
