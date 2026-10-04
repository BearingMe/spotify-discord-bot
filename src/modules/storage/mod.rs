mod error;
mod storage;

pub use error::StorageError;
pub use storage::Storage;

pub type StorageResult<T> = std::result::Result<T, StorageError>;
