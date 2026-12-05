use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    pub workers: usize,
    pub capacity: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    Workers(usize),
    Capacity(usize),
    Unknown(String),
    Missing(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Workers(n) => write!(f, "workers must be 1..=64, got {n}"),
            ConfigError::Capacity(n) => write!(f, "capacity must be 1..=1024, got {n}"),
            ConfigError::Unknown(s) => write!(f, "unknown setting {s}"),
            ConfigError::Missing(k) => write!(f, "missing setting {k}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl PoolConfig {
    pub fn parse(text: &str) -> Result<PoolConfig, ConfigError> {
        let (mut workers, mut capacity) = (None, None);
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (key, value) = part
                .split_once('=')
                .ok_or_else(|| ConfigError::Unknown(part.to_string()))?;
            let key = key.trim();
            let n: usize = value
                .trim()
                .parse()
                .map_err(|_| ConfigError::Unknown(part.to_string()))?;
            match key {
                "workers" => workers = Some(n),
                "capacity" => capacity = Some(n),
                other => return Err(ConfigError::Unknown(other.to_string())),
            }
        }
        let workers = workers.ok_or(ConfigError::Missing("workers"))?;
        let capacity = capacity.ok_or(ConfigError::Missing("capacity"))?;
        if workers == 0 || workers > 64 {
            return Err(ConfigError::Workers(workers));
        }
        if capacity == 0 || capacity > 1024 {
            return Err(ConfigError::Capacity(capacity));
        }
        Ok(PoolConfig { workers, capacity })
    }
}
