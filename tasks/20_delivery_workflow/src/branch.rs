#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchError {
    Empty,
    Protected(String),
    NoPrefix,
    BadSlug(String),
}

impl Branch {
    pub fn parse(_name: &str) -> Result<Branch, BranchError> {
        todo!()
    }

    pub fn is_protected(_name: &str) -> bool {
        todo!()
    }

    pub fn as_str(&self) -> &str {
        todo!()
    }
}
