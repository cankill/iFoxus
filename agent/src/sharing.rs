//! A foreground sharing session serves only the material selected at startup.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Item {
    Url,
    Screen,
    Video,
    Audio,
}
impl Item {
    fn command(name: &str) -> Option<Self> {
        Some(match name {
            "url" => Self::Url,
            "screen" => Self::Screen,
            "video" | "photo" => Self::Video,
            "record" => Self::Audio,
            _ => return None,
        })
    }
    fn tag(self) -> u8 {
        match self {
            Self::Url => b'u',
            Self::Screen => b's',
            Self::Video => b'v',
            Self::Audio => b'a',
        }
    }
    fn limit(self) -> usize {
        match self {
            Self::Url => 4096,
            Self::Screen => 10_000_000,
            _ => 50_000_000,
        }
    }
}
// Keep IPC outside backups and use a short address even for deeply nested databases.
fn runtime(db: &Path) -> io::Result<PathBuf> {
    let meta = fs::metadata(db)?;
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other(
            "choose the agent's private database directory (0700)",
        ));
    }
    Ok(PathBuf::from(format!(
        "/private/tmp/ifocus-share-{uid}-{:x}-{:x}",
        meta.dev(),
        meta.ino()
    )))
}
fn check_runtime(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("invalid sharing session directory"));
    }
    Ok(())
}

fn selected(item: Item, arg: OsString) -> io::Result<Vec<u8>> {
    if item == Item::Url {
        let url = arg
            .to_str()
            .ok_or_else(|| io::Error::other("invalid URL"))?;
        let uri = url
            .parse::<ureq::http::Uri>()
            .map_err(|_| io::Error::other("invalid URL"))?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.host().is_none()
            || uri.authority().is_some_and(|a| a.as_str().contains('@'))
            || url.len() > item.limit()
            || url.chars().any(char::is_whitespace)
        {
            return Err(io::Error::other(
                "choose an HTTP(S) URL without credentials",
            ));
        }
        return Ok(url.as_bytes().to_vec());
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(arg)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("choose a regular media file"));
    }
    let mut data = Vec::new();
    file.take(item.limit() as u64 + 1).read_to_end(&mut data)?;
    let matches_format = match item {
        Item::Screen => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        Item::Video => data.get(4..8) == Some(b"ftyp"),
        Item::Audio => {
            (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE"))
                || data.starts_with(b"ID3")
                || data.first() == Some(&0xff) && data.get(1).is_some_and(|b| b & 0xe0 == 0xe0)
        }
        Item::Url => unreachable!(),
    };
    if !matches_format || data.len() > item.limit() {
        return Err(io::Error::other(
            "choose a PNG screenshot, MP4 video or WAV/MP3 recording within the Telegram upload limit",
        ));
    }
    Ok(data)
}

pub(crate) fn run(db: &Path, mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    if !crate::session::local_terminal() {
        return Err(io::Error::other("start sharing in Terminal on this Mac"));
    }
    let mut assets = HashMap::new();
    while let Some(flag) = args.next() {
        let item = match flag.to_str() {
            Some("--url") => Item::Url,
            Some("--screen") => Item::Screen,
            Some("--video") => Item::Video,
            Some("--audio") => Item::Audio,
            _ => {
                return Err(io::Error::other(
                    "choose --url, --screen, --video or --audio",
                ));
            }
        };
        if assets.contains_key(&item.tag()) {
            return Err(io::Error::other("choose one item per type"));
        }
        let arg = args
            .next()
            .ok_or_else(|| io::Error::other("missing URL or file"))?;
        assets.insert(item.tag(), selected(item, arg)?);
    }
    if assets.is_empty() {
        return Err(io::Error::other("select a URL or media file to share"));
    }
    let runtime = runtime(db)?;
    match fs::DirBuilder::new().mode(0o700).create(&runtime) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        other => other?,
    }
    check_runtime(&runtime)?;
    let guard = fs::File::open(&runtime)?;
    guard
        .try_lock()
        .map_err(|_| io::Error::other("another sharing session is active"))?;
    let path = runtime.join("socket");
    match fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_socket() => fs::remove_file(&path)?,
        Ok(_) => return Err(io::Error::other("unexpected file at sharing socket")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let stop = crate::workspace::stop_flag()?;
    let listener = UnixListener::bind(&path)?;
    let result = (|| {
        listener.set_nonblocking(true)?;
        let start = Instant::now();
        eprintln!(
            "Selected items are available in configured administrators' private Telegram chats for 10 minutes. Ctrl-C ends sharing."
        );
        while start.elapsed() < Duration::from_secs(600)
            && !stop.load(Ordering::Relaxed)
            && crate::session::local_terminal()
        {
            match listener.accept() {
                Ok((mut client, _)) => {
                    let _ = serve_item(&mut client, &assets);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(100))
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    })();
    fs::remove_file(path)?;
    result
}

fn serve_item(stream: &mut UnixStream, assets: &HashMap<u8, Vec<u8>>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut tag = [0];
    stream.read_exact(&mut tag)?;
    let bytes = assets.get(&tag[0]).map(Vec::as_slice).unwrap_or_default();
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(bytes)
}

fn fetch(db: &Path, item: Item) -> io::Result<Vec<u8>> {
    let runtime = runtime(db)?;
    check_runtime(&runtime)?;
    let mut stream = UnixStream::connect(runtime.join("socket"))?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.write_all(&[item.tag()])?;
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if len == 0 || len > item.limit() {
        return Err(io::Error::other("item unavailable"));
    }
    let mut data = vec![0; len];
    stream.read_exact(&mut data)?;
    Ok(data)
}

fn duration(text: &str) -> i64 {
    text.trim()
        .split_once(char::is_whitespace)
        .and_then(|(_, rest)| rest.trim().parse::<i64>().ok())
        .unwrap_or(5)
        .clamp(1, 60)
}

fn audio_excerpt(bytes: &[u8], seconds: i64) -> io::Result<Vec<u8>> {
    let work = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let source = work.path().join(if bytes.starts_with(b"RIFF") {
        "input.wav"
    } else {
        "input.mp3"
    });
    let out = work.path().join("excerpt.m4a");
    fs::write(&source, bytes)?;
    let mut process = Command::new("/usr/bin/avconvert")
        .arg("--source")
        .arg(source)
        .args(["--preset", "PresetAppleM4A", "--duration"])
        .arg(seconds.to_string())
        .arg("--output")
        .arg(&out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = process.try_wait()? {
            if status.success() {
                return fs::read(out);
            }
            return Err(io::Error::other("could not convert the selected audio"));
        }
        if started.elapsed() >= Duration::from_secs(20) {
            let _ = process.kill();
            process.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "audio conversion timed out",
            ));
        }
        thread::sleep(Duration::from_millis(80));
    }
}

pub(crate) fn handle(
    bot: &crate::Telegram,
    db: &Path,
    admins: &[i64],
    update: &Value,
) -> Option<Result<(), Box<dyn std::error::Error>>> {
    if !ifocus::authorized(admins, update) {
        return None;
    }
    let (msg, name, sender, callback) = if let Some(cb) = update.get("callback_query") {
        (
            &cb["message"],
            cb["data"].as_str()?.strip_prefix("\u{c}hub-")?,
            cb["from"]["id"].as_i64()?,
            Some(cb["id"].as_str()?),
        )
    } else {
        let msg = &update["message"];
        let cmd = msg["text"]
            .as_str()?
            .split_whitespace()
            .next()?
            .strip_prefix('/')?;
        (
            msg,
            cmd.split('@').next()?,
            msg["from"]["id"].as_i64()?,
            None,
        )
    };
    let item = Item::command(name)?;
    let chat = msg["chat"]["id"].as_i64()?;
    if sender != chat || msg["chat"]["type"] != "private" {
        return None;
    }
    Some((|| {
        let send = |method, body| {
            bot.deliver(ifocus::ApiCall {
                method,
                body,
                chart_png: None,
            })
        };
        if let Some(id) = callback {
            send("answerCallbackQuery", json!({"callback_query_id":id}))?;
        }
        let Ok(bytes) = fetch(db, item) else {
            return send(
                "sendMessage",
                json!({"chat_id":chat,"text":"This item is not shared by a local iFocus session."}),
            );
        };
        if item == Item::Url {
            return send(
                "sendMessage",
                json!({"chat_id":chat,"text":std::str::from_utf8(&bytes)?,"link_preview_options":{"is_disabled":true}}),
            );
        }
        let bytes = if item == Item::Audio {
            let seconds = if callback.is_some() {
                5
            } else {
                duration(msg["text"].as_str().unwrap_or(""))
            };
            match audio_excerpt(&bytes, seconds) {
                Ok(clip) => clip,
                Err(_) => {
                    return send(
                        "sendMessage",
                        json!({"chat_id":chat,"text":"Could not prepare the selected audio clip."}),
                    );
                }
            }
        } else {
            bytes
        };
        let (method, field, file, mime, caption) = match item {
            Item::Video => (
                "sendVideo",
                "video",
                "shared.mp4",
                "video/mp4",
                "Video shared from this Mac",
            ),
            Item::Screen => (
                "sendPhoto",
                "photo",
                "screen.png",
                "image/png",
                "Screenshot shared from this Mac",
            ),
            Item::Audio => (
                "sendAudio",
                "audio",
                "shared.m4a",
                "audio/mp4",
                "Previously recorded clip shared from this Mac",
            ),
            _ => unreachable!(),
        };
        match bot.multipart(
            method,
            &json!({"chat_id":chat,"caption":caption}),
            Some((field, file, mime, &bytes)),
        ) {
            Ok(_) => Ok(()),
            Err(crate::Failure::Rejected(401)) => Err("Telegram rejected bot credentials".into()),
            Err(_) => send(
                "sendMessage",
                json!({"chat_id":chat,"text":"Could not deliver the shared file. Try the command again."}),
            ),
        }
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::capture_requests;
    fn wave(seconds: u32) -> Vec<u8> {
        let size = seconds * 44100 * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((size + 36).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend([1, 0, 1, 0]);
        bytes.extend(44100u32.to_le_bytes());
        bytes.extend(88200u32.to_le_bytes());
        bytes.extend([2, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        bytes.resize(bytes.len() + size as usize, 0);
        bytes
    }

    #[test]
    fn delivery_uses_only_selected_material_in_an_admins_private_chat() {
        let db = tempfile::tempdir().unwrap();
        fs::set_permissions(db.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = runtime(db.path()).unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .or_else(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(e)
                }
            })
            .unwrap();
        check_runtime(&path).unwrap();
        let sock = path.join("socket");
        let listener = UnixListener::bind(&sock).unwrap();
        let url = "https://example.org/article?section=2";
        let assets = HashMap::from([
            (b'u', url.as_bytes().to_vec()),
            (b's', b"sample PNG".to_vec()),
            (b'v', b"sample MP4".to_vec()),
            (b'a', wave(2)),
        ]);
        let server = thread::spawn(move || {
            for stream in listener.incoming().take(5) {
                serve_item(&mut stream.unwrap(), &assets).unwrap();
            }
        });
        let message = |sender, chat, kind, cmd| json!({"message":{"from":{"id":sender},"chat":{"type":kind,"id":chat},"text":cmd}});
        let (bot, http) = capture_requests(6);
        for (sender, chat, kind) in [(7, 7, "private"), (42, -12, "group"), (42, 11, "private")] {
            assert!(
                handle(
                    &bot,
                    db.path(),
                    &[42],
                    &message(sender, chat, kind, "/screen")
                )
                .is_none()
            );
        }
        for cmd in ["/url", "/video", "/photo", "/record"] {
            handle(&bot, db.path(), &[42], &message(42, 42, "private", cmd))
                .unwrap()
                .unwrap();
        }
        let button = json!({"callback_query":{"id":"q","data":"\u{c}hub-screen","from":{"id":42},"message":{"chat":{"id":42,"type":"private"}}}});
        handle(&bot, db.path(), &[42], &button).unwrap().unwrap();
        let requests = http.join().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&requests[0].1).unwrap()["text"],
            url
        );
        for (index, method, field, expected) in [
            (1, "sendVideo", "video", "sample MP4"),
            (2, "sendVideo", "video", "sample MP4"),
            (3, "sendAudio", "audio", "ftyp"),
            (5, "sendPhoto", "photo", "sample PNG"),
        ] {
            assert!(
                requests[index]
                    .0
                    .starts_with(&format!("POST /botTEST/{method} "))
            );
            let body = String::from_utf8_lossy(&requests[index].1);
            assert!(
                body.contains(&format!("name=\"{field}\"; filename=")) && body.contains(expected)
            );
        }
        assert!(
            requests[4]
                .0
                .starts_with("POST /botTEST/answerCallbackQuery ")
        );
        server.join().unwrap();
        fs::remove_file(sock).unwrap();
        fs::remove_dir(path).unwrap();
        let (offline, http) = capture_requests(1);
        handle(
            &offline,
            db.path(),
            &[42],
            &message(42, 42, "private", "/screen"),
        )
        .unwrap()
        .unwrap();
        let response = http.join().unwrap();
        assert!(response[0].0.starts_with("POST /botTEST/sendMessage "));
    }

    #[test]
    fn checks_local_selections_before_accepting_requests() {
        assert!(selected(Item::Url, "https://example.org/page".into()).is_ok());
        for url in [
            "file:///etc/hosts",
            "https://secret@example.org/private",
            "bad URL",
        ] {
            assert!(selected(Item::Url, url.into()).is_err());
        }
        for (cmd, expected) in [
            ("/record", 5),
            ("/record invalid", 5),
            ("/record 1 2", 5),
            ("/record 0", 1),
            ("/record 99", 60),
            ("/record 2", 2),
        ] {
            assert_eq!(duration(cmd), expected);
        }
        let encoded = audio_excerpt(&wave(3), 1).unwrap();
        let tmp = tempfile::Builder::new().suffix(".m4a").tempfile().unwrap();
        fs::write(tmp.path(), encoded).unwrap();
        let info = Command::new("/usr/bin/afinfo")
            .arg(tmp.path())
            .output()
            .unwrap();
        let info = String::from_utf8_lossy(&info.stdout);
        let length = info
            .lines()
            .find_map(|line| line.trim().strip_prefix("estimated duration:"))
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        assert!((length - 1.0).abs() < 0.1, "encoded duration {length}");
        let junk = tempfile::NamedTempFile::new().unwrap();
        assert!(selected(Item::Screen, junk.path().into()).is_err());
    }
}
