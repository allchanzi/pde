//! The datagram socket the provider's hooks report to. The session supervisor
//! binds it, so it lives as long as the agent, whoever is attached.
use crate::Result;
use std::{
    fs,
    os::{
        fd::{AsRawFd, RawFd},
        unix::{fs::PermissionsExt, net::UnixDatagram},
    },
    path::Path,
};

pub struct HookSocket {
    socket: UnixDatagram,
}
impl HookSocket {
    /// Bind `path` (inside a private 0700 directory) for this user's hooks only.
    pub fn bind(path: &Path) -> Result<Self> {
        let socket = UnixDatagram::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        // Authenticate datagrams as originating from this Unix user. macOS has no
        // per-datagram credentials; there the 0700 directory and 0600 socket gate senders.
        #[cfg(target_os = "linux")]
        {
            let enabled: libc::c_int = 1;
            if unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PASSCRED,
                    (&enabled as *const libc::c_int).cast(),
                    std::mem::size_of_val(&enabled) as _,
                )
            } < 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(Self { socket })
    }
    pub fn fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }
    pub fn receive(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        // SAFETY: iovec, aligned control storage and msghdr remain valid during recvmsg.
        let mut iov = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        let mut ancillary = [0usize; 16];
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ancillary.as_mut_ptr().cast();
        msg.msg_controllen = std::mem::size_of_val(&ancillary) as _;
        let n = unsafe { libc::recvmsg(self.socket.as_raw_fd(), &mut msg, 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
            return Err(std::io::Error::other("truncated observer event"));
        }
        #[cfg(target_os = "linux")]
        Self::check_credentials(&msg)?;
        Ok(n as usize)
    }
    #[cfg(target_os = "linux")]
    fn check_credentials(msg: &libc::msghdr) -> std::io::Result<()> {
        let header = unsafe { libc::CMSG_FIRSTHDR(msg) };
        if header.is_null()
            || unsafe {
                (*header).cmsg_level != libc::SOL_SOCKET
                    || (*header).cmsg_type != libc::SCM_CREDENTIALS
                    || (*header).cmsg_len
                        < libc::CMSG_LEN(std::mem::size_of::<libc::ucred>() as _) as usize
            }
        {
            return Err(std::io::Error::other("missing observer credentials"));
        }
        let credentials =
            unsafe { std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<libc::ucred>()) };
        if credentials.uid != unsafe { libc::geteuid() } {
            return Err(std::io::Error::other("foreign observer user"));
        }
        Ok(())
    }
}
