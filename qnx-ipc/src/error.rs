use core::fmt;

/// A QNX error number (`errno`), as returned by the kernel calls.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Errno(pub i32);

pub type Result<T> = core::result::Result<T, Errno>;

impl Errno {
    pub const EOK: Errno = Errno(0);
    pub const EPERM: Errno = Errno(libc::EPERM);
    pub const ENOENT: Errno = Errno(libc::ENOENT);
    pub const ESRCH: Errno = Errno(libc::ESRCH);
    pub const EINTR: Errno = Errno(libc::EINTR);
    pub const EIO: Errno = Errno(libc::EIO);
    pub const EBADF: Errno = Errno(libc::EBADF);
    pub const EAGAIN: Errno = Errno(libc::EAGAIN);
    pub const ENOMEM: Errno = Errno(libc::ENOMEM);
    pub const EACCES: Errno = Errno(libc::EACCES);
    pub const EBUSY: Errno = Errno(libc::EBUSY);
    pub const EINVAL: Errno = Errno(libc::EINVAL);
    pub const ENOSPC: Errno = Errno(libc::ENOSPC);
    pub const ENOSYS: Errno = Errno(libc::ENOSYS);
    pub const ENOTTY: Errno = Errno(libc::ENOTTY);
    pub const EBADMSG: Errno = Errno(libc::EBADMSG);
    pub const EMSGSIZE: Errno = Errno(libc::EMSGSIZE);
    pub const ENOTSUP: Errno = Errno(libc::ENOTSUP);
    pub const EOVERFLOW: Errno = Errno(libc::EOVERFLOW);
    pub const ETIMEDOUT: Errno = Errno(libc::ETIMEDOUT);

    /// The calling thread's errno.
    pub fn last() -> Errno {
        Errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO))
    }

    /// Turn a `*_r` kernel call's return value (negative errno on failure)
    /// into a Result.
    #[cfg_attr(not(target_os = "qnx"), allow(dead_code))]
    pub(crate) fn check_r<T: Into<i64> + Copy>(ret: T) -> Result<T> {
        let v: i64 = ret.into();
        if v < 0 {
            Err(Errno(-v as i32))
        } else {
            Ok(ret)
        }
    }
}

impl fmt::Debug for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Errno({}: {})", self.0, self)
    }
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let e = std::io::Error::from_raw_os_error(self.0);
        let s = e.to_string();
        // io::Error appends " (os error N)"; keep only the message.
        f.write_str(s.split(" (os error").next().unwrap_or(&s))
    }
}

impl std::error::Error for Errno {}

impl From<Errno> for std::io::Error {
    fn from(e: Errno) -> Self {
        std::io::Error::from_raw_os_error(e.0)
    }
}
