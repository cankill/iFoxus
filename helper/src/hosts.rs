use ifocus_helper::{Command, Request};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use tempfile::NamedTempFile;

fn rewrite(original: &[u8], request: &Request) -> Vec<u8> {
    let mut output = Vec::with_capacity(original.len());
    let mut missing: BTreeSet<_> = request.domains.iter().map(|s| s.as_bytes()).collect();
    let mut crlf = false;
    for line in original.split_inclusive(|b| *b == b'\n') {
        let content = line.strip_suffix(b"\n").unwrap_or(line);
        let content = content.strip_suffix(b"\r").unwrap_or(content);
        crlf |= line.ends_with(b"\r\n");
        let comment = content
            .iter()
            .position(|b| *b == b'#')
            .unwrap_or(content.len());
        let tokens: Vec<_> = content[..comment]
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.len() < 2
            || !std::str::from_utf8(tokens[0])
                .ok()
                .is_some_and(|s| s.parse::<std::net::IpAddr>().is_ok())
        {
            output.extend_from_slice(line);
            continue;
        }
        let mut keep = Vec::new();
        for &host in &tokens[1..] {
            let requested = request
                .domains
                .iter()
                .find(|d| host.eq_ignore_ascii_case(d.as_bytes()));
            let retain = match requested {
                None => true,
                Some(domain) if request.command == Command::Block && tokens[0] == b"127.0.0.1" => {
                    missing.remove(domain.as_bytes())
                }
                Some(_) => false,
            };
            if retain {
                keep.push(host);
            }
        }
        if keep.len() == tokens.len() - 1 {
            output.extend_from_slice(line);
            continue;
        }
        if !keep.is_empty() {
            output.extend_from_slice(tokens[0]);
            for host in keep {
                output.push(b'\t');
                output.extend_from_slice(host);
            }
            if comment < content.len() {
                output.push(b' ');
            }
        } else if comment == content.len() {
            continue;
        }
        output.extend_from_slice(&content[comment..]);
        output.extend_from_slice(&line[content.len()..]);
    }
    if request.command == Command::Block && !missing.is_empty() {
        let newline: &[u8] = if crlf { b"\r\n" } else { b"\n" };
        if !output.is_empty() && !output.ends_with(b"\n") {
            output.extend_from_slice(newline);
        }
        output.extend_from_slice(b"127.0.0.1");
        for domain in missing {
            output.push(b'\t');
            output.extend_from_slice(domain);
        }
        output.extend_from_slice(newline);
    }
    output
}

pub fn apply(path: &Path, request: &Request) -> io::Result<()> {
    request.validate()?;
    if request.command == Command::Status {
        return Ok(());
    }
    let mut source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = source.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("hosts must be a regular file"));
    }
    let mut original = Vec::new();
    source.read_to_end(&mut original)?;
    let updated = rewrite(&original, request);
    if updated == original {
        return Ok(());
    }
    let mut replacement = NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| io::Error::other("missing hosts directory"))?,
    )?;
    replacement.write_all(&updated)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // Preserve the system file's ownership, mode, ACL and extended attributes.
        if unsafe {
            libc::fcopyfile(
                source.as_raw_fd(),
                replacement.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_METADATA,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    replacement.as_file().sync_all()?;
    let current = fs::symlink_metadata(path)?;
    let signature = |m: &fs::Metadata| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len());
    if signature(&meta) != signature(&current) {
        return Err(io::Error::other("hosts changed concurrently"));
    }
    replacement.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_only_requested_aliases_and_retries_are_idempotent() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("hosts");
        let original =
            b"# untouched\r\n::1\tlocalhost\r\n10.1.2.3 foo youtube.com bar # manual\r\n";
        fs::write(&p, original).unwrap();
        let mut req = Request {
            command: Command::Block,
            domains: vec!["www.youtube.com".into(), "youtube.com".into()],
        };
        apply(&p, &req).unwrap();
        let updated = fs::read(&p).unwrap();
        apply(&p, &req).unwrap();
        assert_eq!(updated, fs::read(&p).unwrap());
        assert_eq!(&updated,b"# untouched\r\n::1\tlocalhost\r\n10.1.2.3\tfoo\tbar # manual\r\n127.0.0.1\twww.youtube.com\tyoutube.com\r\n");
        req.domains.push("example.org".into());
        assert!(apply(&p, &req).is_err());
        assert_eq!(updated, fs::read(&p).unwrap());
        req.domains.pop();
        req.command = Command::Unblock;
        apply(&p, &req).unwrap();
        assert_eq!(
            fs::read(&p).unwrap(),
            b"# untouched\r\n::1\tlocalhost\r\n10.1.2.3\tfoo\tbar # manual\r\n"
        );
    }
}
