//! A scheduled authorization must have a matching owner-only grant file.
//! In-place invalidation can revoke it even if directory replacement fails.

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(super) const FILE: &str = "hotword-schedule.grant";

pub(super) type Id = [u8; 16];

pub(super) fn issue(path: &Path) -> io::Result<Id> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| io::Error::other("could not create authorization"))?;
    crate::durable::write_private(path, &id)?;
    Ok(id)
}

pub(super) fn matches(path: &Path, id: Id) -> bool {
    let mut bytes = Vec::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .and_then(|file| file.take(17).read_to_end(&mut bytes))
        .is_ok()
        && bytes == id
}

pub(super) fn invalidate(path: &Path) -> io::Result<()> {
    match OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file.sync_all(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
