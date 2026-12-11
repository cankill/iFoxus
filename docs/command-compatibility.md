# Go command compatibility

Reference: cankill/parental-control at 7701f25. Issue numbers refer to GitHub issues in cankill/iFoxus. The table records the reference contract and the ticket that owns it.

| Issue | Commands | Callback actions | Observable behavior |
| --- | --- | --- | --- |
| #2 | /stats, /hourly, /daily, /weekly | hub-hourly, hub-daily, hub-weekly, stat-prev/next, day-prev/next, week-prev/next | Send the selected period with separate app and site totals. Edit the original message for navigation. The integer payload is the shift from the current period. Daily navigation searches back 370 days. Hour buttons follow Go’s UTC hour truncation, which can select an adjacent local hour in time zones with fractional-hour offsets. |
| #3 | /info NAME, /activity | activity-hourly, activity-daily, activity-weekly, activity-prev/next | Look up matching tracked apps. Show aggregate keyboard/mouse activity for a period and navigate using a numeric period and shift separated by a colon. |
| #4 | /web, /url, /sites | hub-url, hub-sites, sites-prev/next | Show browser menu, current tab or hourly domain report. Historical site reports and their integer shift buttons are also used by #2. |
| #5 | /youtube | 30-minutes, 1-hour, block, un-block | Apply an allowed interval or change the current restriction via the helper. |
| #6 | /media, /photo, /video, /screen, /record [seconds] | hub-video, hub-photo, hub-screen, hub-record | Media menu and direct commands use the corresponding macOS permissions. The legacy photo command and button return a five-second video. Audio defaults to five seconds and accepts an integer duration clamped to 1–60 seconds. |
| #7 | /presence, /presence_on [schedule], /presence_off, /presence_status | hub-presence, hub-presence-settings, presence-enable/disable/status/check, presence-report-day/week/prev/next | Show or change presence settings, check the current status and navigate historical summaries. The schedule accepts the Go duration, time and weekday forms. |
| #8, #9 | /chin | face-touch-label | Show classifier statistics and record the selected label for a sample. Label payloads carry the record ID and watch/ignore. |

The historical report reader accepts Go's form-feed callback prefix followed by the action and optional pipe-delimited payload. On archive copies, live foreground markers are unavailable. Telegram administrator IDs come from the explicit local configuration. A missing allowlist stops startup.

The Rust agent supports local sharing in private administrator chats. During a foreground `ifocus share` session the URL and media commands deliver the items chosen on the Mac at startup. Unlike the Go commands, they do not query the current tab or start a new recording. Audio is trimmed from the start of the selected file using the same duration and bounds as Go. Both direct commands and the existing hub buttons use the same source.
