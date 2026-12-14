//! Filesystem primitives for state that must remain private to the current user.
//!
//! Windows fork for «Голос»: Windows has no POSIX mode bits. Directories are
//! created normally and files are checked to be regular; the Unix permission
//! checks stay on Unix.

use std::fs::{self, File, Metadata};
use std::io;
use std::path::Path;

pub const PRIVATE_FILE_MODE: u32 = 0o600;

pub fn prepare_directory(path: &Path) -> Result<(), PrivateDirectoryError> {
    fs::create_dir_all(path).map_err(PrivateDirectoryError::Create)?;
    let metadata = fs::symlink_metadata(path).map_err(PrivateDirectoryError::Inspect)?;
    if !metadata.file_type().is_dir() {
        return Err(PrivateDirectoryError::NotDirectory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::path::PathBuf;

        let expected_uid = rustix::process::getuid().as_raw();
        if metadata.uid() != expected_uid {
            return Err(PrivateDirectoryError::WrongOwner {
                expected_uid,
                actual_uid: metadata.uid(),
            });
        }
        if metadata.permissions().mode() & 0o777 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                .map_err(PrivateDirectoryError::SetPermissions)?;
        }
        let _ = PathBuf::new();
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum PrivateDirectoryError {
    #[error("failed to create the directory")]
    Create(#[source] io::Error),

    #[error("failed to inspect the directory")]
    Inspect(#[source] io::Error),

    #[error("the path is not a directory")]
    NotDirectory,

    #[error("the directory belongs to uid {actual_uid}, expected uid {expected_uid}")]
    WrongOwner { expected_uid: u32, actual_uid: u32 },

    #[error("failed to secure the directory permissions")]
    SetPermissions(#[source] io::Error),
}

/// For files the daemon writes, and therefore owns: a drifted mode is repaired.
pub fn prepare_file(file: &File) -> Result<Metadata, PrivateFileError> {
    let metadata = own_regular_file(file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.permissions().mode() & 0o777 != PRIVATE_FILE_MODE {
            file.set_permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE))
                .map_err(PrivateFileError::SetPermissions)?;
        }
        let _ = metadata.uid();
    }
    Ok(metadata)
}

/// For files the daemon reads back: a drifted mode is refused, never repaired.
pub fn verify_file(file: &File) -> Result<Metadata, PrivateFileError> {
    let metadata = own_regular_file(file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let actual_mode = metadata.permissions().mode() & 0o777;
        if actual_mode != PRIVATE_FILE_MODE {
            return Err(PrivateFileError::NotPrivate {
                expected_mode: PRIVATE_FILE_MODE,
                actual_mode,
            });
        }
        let _ = metadata.uid();
    }
    Ok(metadata)
}

fn own_regular_file(file: &File) -> Result<Metadata, PrivateFileError> {
    let metadata = file.metadata().map_err(PrivateFileError::Inspect)?;
    if !metadata.is_file() {
        return Err(PrivateFileError::NotRegularFile);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let expected_uid = rustix::process::getuid().as_raw();
        if metadata.uid() != expected_uid {
            return Err(PrivateFileError::WrongOwner {
                expected_uid,
                actual_uid: metadata.uid(),
            });
        }
    }
    Ok(metadata)
}

#[derive(Debug, thiserror::Error)]
pub enum PrivateFileError {
    #[error("failed to inspect the file")]
    Inspect(#[source] io::Error),

    #[error("the path is not a regular file")]
    NotRegularFile,

    #[error("the file belongs to uid {actual_uid}, expected uid {expected_uid}")]
    WrongOwner { expected_uid: u32, actual_uid: u32 },

    #[error("the file has mode {actual_mode:o}; expected {expected_mode:o}")]
    NotPrivate {
        expected_mode: u32,
        actual_mode: u32,
    },

    #[error("failed to secure the file permissions")]
    SetPermissions(#[source] io::Error),
}
