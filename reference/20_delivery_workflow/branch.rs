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
    pub fn parse(name: &str) -> Result<Branch, BranchError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(BranchError::Empty);
        }
        if Self::is_protected(name) {
            return Err(BranchError::Protected(name.to_string()));
        }
        let Some((prefix, slug)) = name.split_once('/') else {
            return Err(BranchError::NoPrefix);
        };
        if prefix != "feature" && prefix != "fix" {
            return Err(BranchError::NoPrefix);
        }
        if slug.is_empty()
            || !slug.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '.'
            })
        {
            return Err(BranchError::BadSlug(slug.to_string()));
        }
        Ok(Branch(name.to_string()))
    }

    pub fn is_protected(name: &str) -> bool {
        matches!(name, "main" | "master" | "dev" | "develop") || name.starts_with("breadboard/")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
