//! Shared error type for `decibles-core`.

use std::path::PathBuf;
use thiserror::Error;

/// Errors produced by core operations (config I/O, path resolution).
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("could not parse configuration file {path}: {source}")]
    ConfigParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("could not write configuration file {path}: {source}")]
    ConfigWrite {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },

    #[error("{0}")]
    Other(String),
}

/// Convenience alias used throughout `decibles-core`.
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_error_converts_and_displays() {
        let err: CoreError = std::io::Error::new(std::io::ErrorKind::NotFound, "nope").into();
        assert!(err.to_string().contains("nope"));
    }

    #[test]
    fn other_error_displays_message() {
        let err = CoreError::Other("something went wrong".into());
        assert_eq!(err.to_string(), "something went wrong");
    }
}
