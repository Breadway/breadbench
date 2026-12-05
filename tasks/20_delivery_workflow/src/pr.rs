use std::collections::BTreeMap;

use crate::issue::Issue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Green,
    Red,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub head: String,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    pub number: u64,
    pub head: String,
    pub checks: BTreeMap<String, CheckState>,
    pub review: Option<Review>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeError {
    IssueNotInReview,
    PrNotLinked { issue_pr: Option<u64>, pr: u64 },
    WrongHead { at: String, head: String },
    ChecksNotGreen(Vec<String>),
    NoApproval,
    StaleReview { reviewed: String, head: String },
    ChangesRequested,
    NotAuthorized,
}

impl Pr {
    pub fn merge(
        &self,
        _issue: &Issue,
        _at_head: &str,
        _authorized: bool,
    ) -> Result<(), MergeError> {
        todo!()
    }
}
