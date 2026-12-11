//! Narrow, one-request-per-connection protocol for the local domain blocker.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::Duration,
};

pub const SOCKET: &str = "/var/run/com.simplemoves.ifocusd.sock";
pub const YOUTUBE: [&str; 2] = ["youtube.com", "www.youtube.com"];
const ALLOWED: [&str; 4] = [
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "youtu.be",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Command {
    Block,
    Unblock,
    Status,
}
#[derive(Serialize, Deserialize)]
pub struct Request {
    pub command: Command,
    pub domains: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Request {
    pub fn validate(&self) -> io::Result<()> {
        if self.command == Command::Status {
            return if self.domains.is_empty() {
                Ok(())
            } else {
                Err(io::Error::other("status takes no domains"))
            };
        }
        if self.domains.is_empty()
            || self.domains.len() > ALLOWED.len()
            || self.domains.iter().any(|s| !ALLOWED.contains(&s.as_str()))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "domain not allowed",
            ));
        }
        Ok(())
    }
}
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0, 0);
        // getpeereid reads credentials from the connected kernel socket.
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = stream;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "requires macOS peer credentials",
        ))
    }
}
pub fn timeout(stream: &UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))
}
pub fn receive<T: DeserializeOwned>(stream: &UnixStream) -> io::Result<T> {
    let mut data = Vec::new();
    BufReader::new(stream.take(4097)).read_until(b'\n', &mut data)?;
    if data.len() > 4096 || data.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid message",
        ));
    }
    Ok(serde_json::from_slice(&data)?)
}
pub fn send<T: Serialize>(mut stream: &UnixStream, value: &T) -> io::Result<()> {
    let mut data = serde_json::to_vec(value)?;
    data.push(b'\n');
    stream.write_all(&data)
}
pub fn youtube(command: Command) -> io::Result<()> {
    request(&Request {
        command,
        domains: YOUTUBE.iter().map(|s| s.to_string()).collect(),
    })
}
pub fn check() -> io::Result<()> {
    request(&Request {
        command: Command::Status,
        domains: vec![],
    })
}
fn request(request: &Request) -> io::Result<()> {
    let stream = UnixStream::connect(SOCKET)?;
    timeout(&stream)?;
    if peer_uid(&stream)? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid helper owner",
        ));
    }
    send(&stream, request)?;
    let reply: Reply = receive(&stream)?;
    if reply.success {
        Ok(())
    } else {
        Err(io::Error::other(
            reply
                .error
                .unwrap_or_else(|| "helper rejected request".into()),
        ))
    }
}
