#[cfg(target_os = "macos")]
mod tracking;
#[cfg(target_os = "macos")]
mod workspace;

use chrono::Local;
use ifocus::{History, handle};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, env, error::Error, path::PathBuf, thread, time::Duration};

struct Telegram {
    http: ureq::Agent,
    endpoint: String,
}

#[derive(Deserialize)]
struct Reply {
    ok: bool,
    result: Option<Value>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<RetryParameters>,
}

#[derive(Deserialize)]
struct RetryParameters {
    retry_after: Option<u64>,
}

enum Failure {
    Retry(u64),
    Rejected(i64),
}

impl Telegram {
    fn call(&self, method: &str, payload: &Value) -> Result<Value, Failure> {
        loop {
            let response = self
                .http
                .post(format!("{}/{method}", self.endpoint))
                .send_json(payload)
                .map_err(|_| Failure::Retry(3))?;
            let status = response.status().as_u16();
            let reply: Reply = response
                .into_body()
                .read_json()
                .map_err(|_| Failure::Retry(3))?;
            if reply.ok {
                return Ok(reply.result.unwrap_or(Value::Null));
            }
            let code = reply.error_code.unwrap_or(i64::from(status));
            if code == 429 {
                thread::sleep(Duration::from_secs(
                    reply
                        .parameters
                        .and_then(|p| p.retry_after)
                        .unwrap_or(3)
                        .max(1),
                ));
                continue;
            }
            if method == "editMessageText"
                && code == 400
                && reply
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains("message is not modified")
            {
                return Ok(Value::Null);
            }
            return Err(if code >= 500 {
                Failure::Retry(3)
            } else {
                Failure::Rejected(code)
            });
        }
    }

    fn serve(&self, history: &History, admins: &[i64]) -> Result<(), Box<dyn Error>> {
        let mut offset = 0;
        loop {
            let poll = json!({
                "offset": offset,
                "timeout": 25,
                "allowed_updates": ["message", "callback_query"]
            });
            let updates = match self.call("getUpdates", &poll) {
                Ok(value) => value,
                Err(Failure::Retry(secs)) => {
                    thread::sleep(Duration::from_secs(secs));
                    continue;
                }
                Err(Failure::Rejected(code)) => {
                    return Err(format!("Telegram rejected getUpdates ({code})").into());
                }
            };
            for update in updates.as_array().ok_or("invalid update list")? {
                let id = update["update_id"].as_i64().ok_or("invalid update id")?;
                match handle(history, admins, Local::now(), update) {
                    Ok(calls) => {
                        for call in calls {
                            loop {
                                match self.call(call.method, &call.body) {
                                    Ok(_) => break,
                                    Err(Failure::Retry(secs)) => {
                                        thread::sleep(Duration::from_secs(secs))
                                    }
                                    Err(Failure::Rejected(401)) => {
                                        return Err("Telegram rejected bot credentials".into());
                                    }
                                    Err(Failure::Rejected(code)) => {
                                        eprintln!("Telegram rejected {} ({code})", call.method);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => eprintln!("Report unavailable: {err}"),
                }
                offset = id.checked_add(1).ok_or("invalid update id")?;
            }
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "usage: ifocus reports ARCHIVE_DIRECTORY | ifocus track DATABASE_DIRECTORY";
    let mode = args.next().ok_or(usage)?;
    let archive = PathBuf::from(args.next().ok_or(usage)?);
    if args.next().is_some() {
        return Err(usage.into());
    }
    #[cfg(target_os = "macos")]
    if mode == "track" {
        workspace::track(&archive)?;
        return Ok(());
    }
    if mode != "reports" {
        return Err(usage.into());
    }
    let mut settings = HashMap::new();
    if let Some(path) = env::var_os("IFOCUS_ENV").or_else(|| env::var_os("PARENTAL_CONTROL_ENV")) {
        for entry in dotenvy::from_path_iter(path).map_err(|_| "cannot open environment file")? {
            let (key, value) = entry.map_err(|_| "invalid environment file")?;
            settings.insert(key, value);
        }
    }
    let setting = |name: &str| env::var(name).ok().or_else(|| settings.get(name).cloned());
    let token = setting("TG_BOT_TOKEN").ok_or("TG_BOT_TOKEN is required")?;
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-_".contains(&b))
    {
        return Err("invalid TG_BOT_TOKEN".into());
    }
    let admins = setting("TG_ADMIN_IDS")
        .ok_or("TG_ADMIN_IDS is required")?
        .split(',')
        .map(|v| v.trim().parse::<i64>())
        .collect::<Result<Vec<_>, _>>()?;
    if admins.iter().any(|id| *id <= 0) {
        return Err("invalid TG_ADMIN_IDS".into());
    }
    let history = History::load(&archive)?;
    let http = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(40)))
        .build()
        .into();
    let telegram = Telegram {
        http,
        endpoint: format!("https://api.telegram.org/bot{token}"),
    };
    telegram.serve(&history, &admins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn long_poll_replies_to_an_admin_and_acknowledges_both_updates() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/botTEST", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut received = Vec::new();
            let batch = json!([
                {"update_id":15,"message":{"from":{"id":12},"chat":{"id":12},"text":"/stats"}},
                {"update_id":16,"message":{"from":{"id":42},"chat":{"id":42},"text":"/daily"}}
            ]);
            for response in [
                json!({"ok":true,"result":batch}),
                json!({"ok":true,"result":{}}),
                json!({"ok":false,"error_code":401}),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();

                let mut length = None;
                for line in (&mut reader).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        length = Some(v.trim().parse::<usize>().unwrap())
                    }
                }
                let mut body = vec![0; length.unwrap()];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                received.push((first, body));
                let status = if response["ok"] == true {
                    "200 OK"
                } else {
                    "401 Unauthorized"
                };
                let data = response.to_string();
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
            }
            received
        });
        let telegram = Telegram {
            http: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into(),
            endpoint,
        };
        let error = telegram.serve(&History::default(), &[42]).unwrap_err();
        assert!(error.to_string().contains("401"));
        let received = server.join().unwrap();
        for ((request, _), method) in
            received
                .iter()
                .zip(["getUpdates", "sendRichMessage", "getUpdates"])
        {
            assert!(request.starts_with(&format!("POST /botTEST/{method} ")));
        }
        assert_eq!(received[0].1["offset"], 0);
        assert_eq!(received[1].1["chat_id"], 42);
        assert!(received[1].1["rich_message"]["blocks"].is_array());
        assert_eq!(received[2].1["offset"], 17);
    }
}
