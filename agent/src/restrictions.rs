use ifocus::{ApiCall, authorized};
use ifocus_helper::Command;
use serde_json::{Value, json};
use std::{
    io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Action {
    Block,
    Unblock,
    Allow(Duration),
}
impl Action {
    fn parse(data: &str) -> Option<Self> {
        Some(match data {
            "block" => Self::Block,
            "un-block" => Self::Unblock,
            "30-minutes" => Self::Allow(Duration::from_secs(1800)),
            "1-hour" => Self::Allow(Duration::from_secs(3600)),
            _ => return None,
        })
    }
}
struct Job {
    action: Action,
    chat: i64,
    reply: mpsc::Sender<io::Result<()>>,
}
struct Timer {
    retrying: bool,
    end: Instant,
    chat: i64,
    duration: Duration,
}
struct Controller<F> {
    apply: F,
    timer: Option<Timer>,
}
impl<F: Fn(Command) -> io::Result<()>> Controller<F> {
    fn change(&mut self, action: Action, chat: i64, now: Instant) -> io::Result<()> {
        self.timer = match action {
            Action::Allow(duration) => Some(Timer {
                end: now + duration,
                retrying: false,
                chat,
                duration,
            }),
            _ => None,
        };
        (self.apply)(match action {
            Action::Block => Command::Block,
            _ => Command::Unblock,
        })
    }
    fn expire(&mut self, now: Instant) -> Option<ApiCall> {
        if !self.timer.as_ref().is_some_and(|t| t.end <= now) {
            return None;
        }
        let mut t = self.timer.take()?;
        let chat = t.chat;
        let text = if (self.apply)(Command::Block).is_ok() {
            format!(
                "The {} YouTube timer has finished. YouTube is now blocked.",
                if t.duration.as_secs() == 1800 {
                    "30m0s"
                } else {
                    "1h0m0s"
                }
            )
        } else {
            let notify = !t.retrying;
            t.retrying = true;
            t.end = now + Duration::from_secs(30);
            self.timer = Some(t);
            if !notify {
                return None;
            }
            "YouTube timer expired. The domain blocker is unavailable. Retrying.".into()
        };
        Some(call(
            "sendRichMessage",
            json!({"chat_id":chat,"rich_message":status(&text)}),
        ))
    }
}
fn status(text: &str) -> Value {
    json!({"blocks":[{"type":"paragraph","text":text}]})
}
fn call(method: &'static str, body: Value) -> ApiCall {
    ApiCall {
        method,
        body,
        chart_png: None,
    }
}

pub struct Restrictions {
    jobs: mpsc::Sender<Job>,
    pub notices: mpsc::Receiver<ApiCall>,
}
impl Restrictions {
    pub fn start() -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (notify, notices) = mpsc::channel();
        thread::spawn(move || {
            let mut state = Controller {
                apply: ifocus_helper::youtube,
                timer: None,
            };
            loop {
                if let Some(message) = state.expire(Instant::now()) {
                    let _ = notify.send(message);
                }
                let job = if let Some(timer) = &state.timer {
                    match inbox.recv_timeout(timer.end.saturating_duration_since(Instant::now())) {
                        Ok(job) => job,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match inbox.recv() {
                        Ok(job) => job,
                        Err(_) => break,
                    }
                };
                let _ = job
                    .reply
                    .send(state.change(job.action, job.chat, Instant::now()));
            }
        });
        Self { jobs, notices }
    }
    pub fn handle(&self, admins: &[i64], update: &Value) -> Option<Vec<ApiCall>> {
        if !authorized(admins, update) {
            return None;
        }
        if let Some(callback) = update.get("callback_query") {
            let action = Action::parse(callback["data"].as_str()?.strip_prefix('\u{c}')?)?;
            let message = &callback["message"];
            let chat = message["chat"]["id"].as_i64()?;
            let message_id = message["message_id"].as_i64()?;
            let id = callback["id"].as_str()?;
            let (reply, rx) = mpsc::channel();
            let success = self
                .jobs
                .send(Job {
                    action,
                    chat,
                    reply,
                })
                .is_ok()
                && matches!(rx.recv(), Ok(Ok(())));
            let text = if success {
                match action {
                    Action::Block => "YouTube blocked.",
                    Action::Unblock => "YouTube unblocked.",
                    Action::Allow(d) if d.as_secs() == 1800 => {
                        "YouTube will be blocked in 30 minutes."
                    }
                    Action::Allow(_) => "YouTube will be blocked in 1 hour.",
                }
            } else {
                "YouTube access could not be changed. Check ifocusd."
            };
            return Some(vec![
                call("answerCallbackQuery", json!({"callback_query_id":id})),
                call(
                    "editMessageText",
                    json!({"chat_id":chat,"message_id":message_id,"rich_message":status(text)}),
                ),
            ]);
        }
        let msg = &update["message"];
        let name = msg["text"]
            .as_str()?
            .split_whitespace()
            .next()?
            .split('@')
            .next()?;
        if !name.eq_ignore_ascii_case("/youtube") {
            return None;
        }
        let buttons:Vec<_>=[("30m","30-minutes"),("1h","1-hour"),("Block","block"),("Unblock","un-block")].iter().map(|(text,action)|json!({"text":text,"style":"link","callback_data":format!("\u{c}{action}")})).collect();
        Some(vec![call(
            "sendRichMessage",
            json!({"chat_id":msg["chat"]["id"].as_i64()?,"reply_parameters":{"message_id":msg["message_id"].as_i64()?},"rich_message":{"blocks":[{"type":"heading","size":6,"text":"YouTube access"},{"type":"buttons","align":"center","buttons":buttons}]}}),
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[test]
    fn only_the_latest_successful_timer_can_block() {
        let calls = RefCell::new(Vec::new());
        let now = Instant::now();
        let first = Duration::from_secs(1800);
        let second = Duration::from_secs(3600);
        let mut c = Controller {
            apply: |op| {
                calls.borrow_mut().push(op);
                Ok(())
            },
            timer: None,
        };
        c.change(Action::Allow(first), 1, now).unwrap();
        c.change(Action::Allow(second), 2, now).unwrap();
        assert!(c.expire(now + first).is_none());
        assert_eq!(c.expire(now + second).unwrap().body["chat_id"], 2);
        assert!(c.expire(now + second).is_none());
        c.change(Action::Allow(first), 3, now).unwrap();
        c.change(Action::Unblock, 3, now).unwrap();
        assert!(c.expire(now + first).is_none());
        assert_eq!(
            *calls.borrow(),
            [
                Command::Unblock,
                Command::Unblock,
                Command::Block,
                Command::Unblock,
                Command::Unblock
            ]
        );
    }
    #[test]
    fn helper_outage_retries_until_a_new_command_or_restart() {
        let online = std::cell::Cell::new(true);
        let apply = |_| {
            if online.get() {
                Ok(())
            } else {
                Err(io::Error::other("offline"))
            }
        };
        let now = Instant::now();
        let duration = Duration::from_secs(1800);
        let mut c = Controller { apply, timer: None };
        c.change(Action::Allow(duration), 7, now).unwrap();
        online.set(false);
        assert!(c.expire(now + duration).is_some());
        assert!(c.timer.as_ref().unwrap().retrying);
        online.set(true);
        assert!(c.expire(now + duration + Duration::from_secs(30)).is_some());
        assert!(c.timer.is_none());
        c.change(Action::Allow(duration), 7, now).unwrap();
        online.set(false);
        assert!(c.change(Action::Unblock, 7, now).is_err());
        assert!(c.timer.is_none());
        assert!(c.change(Action::Allow(duration), 7, now).is_err());
        assert!(c.timer.is_some());
        let mut restarted = Controller { apply, timer: None };
        assert!(restarted.expire(now + duration).is_none());
    }
}
