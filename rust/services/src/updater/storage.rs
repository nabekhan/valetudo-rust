use super::Failure;

/// Filesystem measurements supplied by the embedding runtime in bytes.
#[derive(Debug, Copy, Clone)]
pub struct Storage {
    /// Capacity of the filesystem containing the executable.
    pub capacity: u64,
    /// Available space on the executable's filesystem.
    pub available: u64,
    /// Writable bytes available in the temporary directory, zero if unavailable.
    pub temporary: u64,
    /// Writable bytes available in shared memory, zero if unavailable.
    pub shared: u64,
    /// Whether the destination is writable.
    pub writable: bool,
}

impl Storage {
    pub(crate) fn survey(self) -> Result<(bool, &'static str), Failure> {
        const REGULAR: u64 = 40 * 1024 * 1024;
        const UPX: u64 = 20 * 1024 * 1024;
        if !self.writable {
            return Err(Failure(
                "not_writable",
                "Binary location is not writable".into(),
            ));
        }
        for (compressed, size) in [(false, REGULAR), (true, UPX)] {
            if self.available <= size || (!compressed && self.capacity < REGULAR * 3) {
                continue;
            }
            if self.temporary > size {
                return Ok((compressed, "/tmp"));
            }
            if self.shared > size {
                return Ok((compressed, "/dev/shm"));
            }
        }
        Err(Failure(
            "not_enough_space",
            "Insufficient space for the binary or download".into(),
        ))
    }
}
