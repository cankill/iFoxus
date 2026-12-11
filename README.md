# iFocus

The Rust library analyzes one local image at a time on macOS. Use `analyze_presence` for counts of upper bodies and faces, and `ChinDetector::analyze` for chin-pinch detection. Apple Vision supplies face and hand landmarks. A compiled Core ML classifier, when supplied, scores the chin crop only after a geometric match.

The installed binary also accepts `ifocus detect presence IMAGE` and `ifocus detect chin IMAGE [COMPILED_MODEL]`. Both commands print JSON. For a series of selected files, run `ifocus detect presence IMAGE [IMAGE ...]`. It reports the maximum face and human counts across frames, following the Go camera check, and reports an error if any frame cannot be analyzed.

`ifocus detect review COMPILED_MODEL FRAME FRAME [FRAME ...]` selects a candidate from local frames. Pass `-` for geometry-only evaluation. It requires two frames above threshold, returns the zero-based index of the best qualifying frame, and distinguishes alerts from active-learning samples. The three threshold settings use the Go environment names `FACE_TOUCH_THRESHOLD_PERCENT`, `FACE_TOUCH_MODEL_THRESHOLD_PERCENT` and `FACE_TOUCH_ACTIVE_LEARNING_MIN_PERCENT`.

For on-device reminders, run `ifocus gestures /path/to/ChinPinchClassifier.mlmodelc` from Terminal in the Mac user's graphical session. The Mac requests Camera access on first use. Each check analyzes three samples from the video camera in memory and releases the camera between checks. When two samples confirm a model alert, an orange border and “Рука у подбородка” pulse on the display containing the pointer. The interval and visual cooldown default to 10 and 20 seconds. The command reads the Go `FACE_TOUCH_*` settings from the environment or `IFOCUS_ENV`. Ctrl-C ends the session. This mode stores no images and sends no Telegram messages. To exercise the same cue using selected files, run `ifocus detect review --signal MODEL FRAME FRAME`.

To submit a new training example, run `ifocus detect review --for-telegram DATABASE MODEL|- FRAME FRAME [FRAME ...]` in Terminal on the Mac. Set `IFOCUS_ENV` to the agent configuration. The command analyzes the selected images, saves the matching JPEG and its Go-compatible record, and sends the labeling buttons to the configured Telegram administrators. Repeating a submission skips recipients whose delivery was recorded. A failed submission can be retried with the same files. The Mac camera session continues to process its own frames in memory.

## Compatibility baseline

Compare on the same Mac and macOS version with Go commit `7701f25` of `cankill/parental-control`, using identical images and model. Counts, pose mode and threshold decisions must match exactly. The absolute tolerance is 0.000001 for normalized geometry and pose scores, and 0.0001 for the classifier probability. These tolerances are for comparing numeric results. Runtime threshold decisions use the original scores.

Run `cargo test --locked` on macOS with access to Apple Vision and Core ML. Run the differential test with `tests/reference/compare.sh /path/to/parental-control`. To test another already compiled classifier, pass its directory as the second argument. The script builds the Objective-C reference from the pinned Go commit in a temporary directory and runs both detectors on the same fixtures.

The portrait in the test suite is generated, and the blue-tinted frame is derived from it. The tiny SyntheticTint model was trained with the original Swift trainer on two sets of tinted copies of the generated frame. It deliberately separates tints so tests cover both sides of the probability threshold. It is exclusively a test fixture.

The Swift trainer is in `tools/facetouch-trainer/main.swift`. Build it with `xcrun swiftc tools/facetouch-trainer/main.swift -o /tmp/ifocus-train` and run `/tmp/ifocus-train DATASET OUTPUT_DIRECTORY` to train a local classifier. On a repeat run it writes fresh crops to a separate directory and prints that directory. Existing crops are preserved.

## Historical Telegram reports

Build the Rust agent with `cargo build --release -p ifocus`. Start `ifocus reports /path/to/archive` with a copy of a Go statistics database, a Telegram bot token in `TG_BOT_TOKEN`, and an explicit comma-separated `TG_ADMIN_IDS` allowlist. The agent also accepts the Go environment file via `PARENTAL_CONTROL_ENV` or `IFOCUS_ENV`. Environment variables take precedence. The existing Salt configuration supplies the administrator list. Installations that relied on a compiled-in Go default must set their existing administrator IDs in private configuration before starting iFocus.

The command serves Telegram queries until interrupted. Before each authorized update batch it refreshes application and activity buckets published by the Rust tracker. Use a test bot during migration so the running Go service and Rust agent do not compete for updates. The supported commands for historical usage are `/stats`, `/hourly`, `/daily`, `/weekly` and `/sites`. The `/activity` command renders an hourly, daily or weekly PNG with the archived input counts and presence intervals. Old navigation buttons can edit existing charts. Use `/info NAME` to look up tracked applications by the name shown in a usage report. The reader loads the Go `apps` dictionary, including multiple bundles with the same display name. Existing period and navigation buttons remain usable. See the [reference command inventory](docs/command-compatibility.md).

The `/web` and `/media` menus recognize the existing Telegram buttons. Sites opens the domain report, including new local sessions. `/presence` shows the last recorded observation and its timestamp. In a private chat, an authorized administrator can request selected material from an active sharing session. In Terminal on the Mac, run `ifocus share /opt/ifocus/data --url 'https://example.org/page' --screen screenshot.png --video clip.mp4 --audio clip.mp3`. Each option is optional. The session keeps the chosen items in memory for ten minutes or until Ctrl-C. The agent serves the URL, PNG, MP4 or MP3 via `/url`, `/screen`, `/video` (also `/photo`) and `/record`. `/record [seconds]` sends the beginning of the chosen MP3 or WAV as an M4A clip, with a five-second default and a range of 1–60 seconds. Conversion uses temporary files in a private directory. Live capture is outside this session.

In `agent` mode, `/presence_on 22:00-06:00 Mon,Fri` saves an overnight schedule starting on the selected days. A clock time such as `18:30` expires at the next occurrence. A duration such as `1d10h30s` is relative to the current time. `/presence_on` with no argument enables the full week. `/presence_off` preserves the saved window and disables it. The agent uses the Go version-1 settings file and shows whether the schedule applies at the time of the request. Local camera sessions use this schedule. The `reports` command only reads this file.

Use `/presence_status` to view the saved presence schedule and open daily or weekly historical reports. The report shows present, away and unavailable time. `/chin` summarizes the existing face-touch labels, model alerts and training counts from metadata.

For a migration check, `ifocus report-day DATABASE_DIRECTORY YYYY-MM-DD` writes the completed local day's application and domain totals in milliseconds as JSON. This command runs offline.

In `agent` mode an administrator can use the watch and ignore buttons on an existing Go Telegram message. iFocus updates the event and its trainer sidecar, preserves existing metadata and edits the message using the photo identifier already supplied by Telegram. Run `cargo test --locked -p ifocus --bin ifocus swift_trains_on_rust_labels -- --ignored` to train a temporary classifier with Swift and load it from Rust using the synthetic fixtures.

Run `cargo test --locked -p ifocus` for archive compatibility. The fifteen JSON fixtures were produced by the Go report renderer and storage implementation at commit 7701f25 with the synthetic database in `agent/tests/archive` and local time fixed to 12 November 2026 at 14:20.

Run `tests/reference/compare-reports.sh /path/to/parental-control` to regenerate the fifteen expected responses in a temporary directory and compare them with the checked-in fixtures.

## Foreground application time on macOS

Start `ifocus track /path/to/database` in the user's graphical session with an existing, writable database directory. During migration use a private copy of the Go database. Both applications write the same counter files and Go does not participate in the Rust writer lock.

The foreground session listens for application switches through NSWorkspace. It writes elapsed milliseconds to Go-compatible hourly buckets, saves bundle metadata for `/info`, and excludes the macOS login window from usage totals. It checkpoints every 30 seconds and flushes on Ctrl-C or SIGTERM. A separately started `ifocus reports` reading the same directory sees each completed checkpoint. The session measures wall-clock time between activation events, following Go. A locked session is stored as a login-window interval. Sleep without an activation change can count toward the last active application. Time between stopping and restarting the process is excluded.

Add `--activity` to `ifocus track DATABASE_DIRECTORY` to include local input activity. macOS controls access through Input Monitoring. While the command is running, it samples cumulative keyboard and mouse counters once per second and records which categories were active. A ten-second flush, a minute change, or a normal shutdown publishes the five-minute totals and second masks used by Go.

The report comparison script also replays switches across an hour boundary, a lock interval and a restart in Go and Rust, and compares their application counters byte for byte.

For automatic recording by the installed LaunchAgent, run `ifocus recording DATABASE_DIRECTORY apps` as the Mac user. Choose `activity` to include aggregate input counts, or `off` to stop. The setting applies to the selected database, takes effect while the agent is running and survives login. The default is off. Configured Telegram administrators can view reports from this database.

## Site and presence sessions

From Terminal in the logged-in Mac user's graphical session, run `/opt/ifocus/ifocus session /opt/ifocus/data sites` to record foreground website domain time. Use `presence` to record scheduled presence observations, or `both` for both reports. Ctrl-C ends the session. The installed agent serves the updates through the existing Telegram bot. A session is started locally and ends when the terminal closes.

Site timing supports Safari, Chrome, Brave, Edge and Yandex. The browser may request macOS Automation permission. The adapter returns only the website host (including a port when present) or the label “Local file.” Paths, search queries and credentials are excluded. A failed lookup skips that sample. Only one session writes these counters at a time. A delay between polls contributes at most one configured polling interval to the usage report.

Use `ifocus session DATABASE_DIRECTORY camera-presence` to check for a person during idle periods with the Mac camera. This locally started mode follows the saved schedule and gives recent input precedence. A face or person in any of the three frames counts as present. Three empty frames record a miss. Camera errors count as unavailable. The Go miss threshold controls when misses count toward an absence in reports. Camera frames stay in memory and the camera stops between checks.

Presence uses the schedule set by `/presence_on`. With Input Monitoring permission, newly observed keyboard or mouse activity within the idle grace period produces a present sample. Idle time and unavailable input produce an unavailable sample. For an explicit image-based observation, use `ifocus detect presence --record-in DATABASE IMAGE [IMAGE ...]`. The check-in saves the timestamp and the detection result in `presence-check.json` for `/presence`. It adds no time to the daily totals. The image remains at the selected path.

The session reads deployment defaults from environment variables or the Go-compatible file named by `IFOCUS_ENV`. The default site interval is three seconds. Presence defaults to a sixty-second interval, a two-minute idle grace period, and a three-check absence threshold.

## Domain restrictions on macOS

Run `ifocus agent DATABASE_DIRECTORY` to serve reports and the administrator-only `/youtube` menu. The timer belongs to this process. A new command supersedes the previous timer immediately. If the helper is unavailable at expiry, the agent reports the failure and retries the block every 30 seconds until it succeeds or a new command cancels it. Restarting the process cancels the countdown and preserves the existing hosts entries, as in Go.

The local daemon `ifocusd --agent-uid UID` runs as root. Its socket is accessible to the configured user and root. Both peers check kernel-supplied credentials. The protocol accepts the four domain names in the Go allowlist. The Telegram buttons change only youtube.com and www.youtube.com. Run `ifocus helper-status` from the agent account for a read-only round trip.
