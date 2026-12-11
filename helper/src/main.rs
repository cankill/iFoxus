mod hosts;
use ifocus_helper::{Reply, Request, SOCKET, peer_uid, receive, send, timeout};
use std::{
    fs, io,
    os::unix::{
        fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::Path,
};

fn handle(stream: &UnixStream, agent_uid: u32, hosts: &Path) -> io::Result<()> {
    timeout(stream)?;
    let result = (|| {
        let uid = peer_uid(stream)?;
        if uid != 0 && uid != agent_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unauthorized",
            ));
        }
        let request: Request = receive(stream)?;
        hosts::apply(hosts, &request)
    })();
    send(
        stream,
        &Reply {
            success: result.is_ok(),
            error: result.err().map(|e| e.to_string()),
        },
    )
}
fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let uid = match (args.next(), args.next(), args.next()) {
        (None, None, None) => 501,
        (Some(option), Some(value), None) if option == "--agent-uid" => value
            .parse::<u32>()
            .ok()
            .filter(|uid| *uid > 0 && *uid < u32::MAX)
            .ok_or_else(|| io::Error::other("invalid agent UID"))?,
        _ => return Err(io::Error::other("usage: ifocusd [--agent-uid UID]")),
    };
    if unsafe { libc::geteuid() } != 0 {
        return Err(io::Error::other("ifocusd requires root"));
    }
    let socket = Path::new(SOCKET);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(socket.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    match fs::symlink_metadata(socket) {
        Ok(m) if m.file_type().is_socket() => fs::remove_file(socket)?,
        Ok(_) => return Err(io::Error::other("socket path is occupied")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    // The parent is root-owned. Limit the socket to the configured account and root.
    unsafe {
        libc::umask(0o177);
    }
    let listener = UnixListener::bind(socket)?;
    std::os::unix::fs::chown(socket, Some(uid), None)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    for stream in listener.incoming() {
        let stream = stream?;
        if let Err(err) = handle(&stream, uid, Path::new("/private/etc/hosts")) {
            eprintln!("ifocusd: {err}");
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ifocus_helper::Command;
    #[test]
    fn kernel_credentials_and_domain_allowlist_gate_socket_requests() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hosts");
        fs::write(&path, "127.0.0.1 localhost\n").unwrap();
        let uid = unsafe { libc::geteuid() };
        let call = |allowed, command, domain: &str| {
            let (client, server) = UnixStream::pair().unwrap();
            send(
                &client,
                &Request {
                    command,
                    domains: vec![domain.into()],
                },
            )
            .unwrap();
            handle(&server, allowed, &path).unwrap();
            receive::<Reply>(&client).unwrap().success
        };
        if uid != 0 {
            assert!(!call(uid.wrapping_add(1), Command::Block, "youtube.com"));
        }
        assert!(!call(uid, Command::Block, "example.org"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "127.0.0.1 localhost\n");
        assert!(call(uid, Command::Block, "youtube.com"));
        assert!(fs::read_to_string(&path).unwrap().contains("youtube.com"));
        assert!(call(uid, Command::Unblock, "youtube.com"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "127.0.0.1 localhost\n");
    }
}
