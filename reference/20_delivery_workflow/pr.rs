use std::collections::BTreeMap;

use crate::issue::{Issue, Status};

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
    pub fn merge(&self, issue: &Issue, at_head: &str, authorized: bool) -> Result<(), MergeError> {
        if issue.status != Status::Review {
            return Err(MergeError::IssueNotInReview);
        }
        if issue.pr != Some(self.number) {
            return Err(MergeError::PrNotLinked {
                issue_pr: issue.pr,
                pr: self.number,
            });
        }
        if at_head != self.head {
            return Err(MergeError::WrongHead {
                at: at_head.to_string(),
                head: self.head.clone(),
            });
        }
        let mut red: Vec<String> = self
            .checks
            .iter()
            .filter(|(_, state)| **state != CheckState::Green)
            .map(|(name, _)| name.clone())
            .collect();
        red.sort();
        if !red.is_empty() {
            return Err(MergeError::ChecksNotGreen(red));
        }
        match &self.review {
            None => Err(MergeError::NoApproval),
            Some(review) if review.head != self.head => Err(MergeError::StaleReview {
                reviewed: review.head.clone(),
                head: self.head.clone(),
            }),
            Some(review) if review.verdict != Verdict::Approved => {
                Err(MergeError::ChangesRequested)
            }
            Some(_) if !authorized => Err(MergeError::NotAuthorized),
            Some(_) => Ok(()),
        }
    }
}
