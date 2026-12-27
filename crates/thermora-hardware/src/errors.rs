use std::io;
use std::num::ParseIntError;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum SensorReadError {
    #[error("Failed to read sensor at {path:?}: {source}")]
    ReadFailed {
        path: PathBuf,

        #[source]
        source: io::Error,
    },

    #[error("Invalid sensor value at {path:?}: {value:?}")]
    InvalidValue {
        path: PathBuf,
        value: String,

        #[source]
        source: ParseIntError,
    },
}
