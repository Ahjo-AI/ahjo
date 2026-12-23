//! Reading a file whose drive now and then has no memory to answer with.
//!
//! WSL reads a Windows drive in pieces that each need an unbroken run of the
//! kernel's memory. On a busy machine there may be none at that moment, and
//! the read fails with "Cannot allocate memory" (ENOMEM) though the file is
//! whole: the same read a moment later succeeds.

use std::io::{ErrorKind, Read, Result, Seek, SeekFrom};
use std::time::Duration;

/// How long to wait before each new try: under two seconds in all, less than
/// a browser or a command waits for its answer. A body being sent waits as
/// long (node-kit's `bytes`).
const WAITS: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_millis(1000),
];

/// Reads as what is in it does, and tries a read that failed for memory
/// again. It sleeps in between: not for a thread that serves others.
pub struct Patient<R>(pub R);

impl<R: Read> Read for Patient<R> {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        for wait in WAITS {
            match self.0.read(into) {
                Err(error) if error.kind() == ErrorKind::OutOfMemory => std::thread::sleep(wait),
                read => return read,
            }
        }
        self.0.read(into)
    }
}

impl<R: Seek> Seek for Patient<R> {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        self.0.seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails once with `error`, then reads.
    struct Fails<'a>(Option<ErrorKind>, &'a [u8]);

    impl Read for Fails<'_> {
        fn read(&mut self, into: &mut [u8]) -> Result<usize> {
            match self.0.take() {
                Some(error) => Err(error.into()),
                None => self.1.read(into),
            }
        }
    }

    #[test]
    fn a_read_that_failed_for_memory_is_tried_again_and_no_other() {
        let read = |error| {
            let mut text = String::new();
            let mut from = Patient(Fails(Some(error), b"whole"));
            from.read_to_string(&mut text).map(|_| text)
        };
        assert_eq!(read(ErrorKind::OutOfMemory).unwrap(), "whole");
        let error = read(ErrorKind::PermissionDenied).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);

        // So is every read that a copy is known by.
        let mut from = Fails(Some(ErrorKind::OutOfMemory), b"whole");
        let mut to = Vec::new();
        let hash = crate::hash(&mut from, &mut to).unwrap();
        assert_eq!(
            hash,
            crate::hash(&mut &b"whole"[..], &mut Vec::new()).unwrap()
        );
        assert_eq!(to, b"whole");
    }
}
