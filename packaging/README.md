# Installing a development build

Run `packaging/build-dmg.sh 0.1.0 target/dist` on an Apple Silicon Mac with Xcode command line tools and Rust. Check the digest in the output directory with `shasum -a 256 -c iFocus-0.1.0-macos-arm64.dmg.sha256`. Run `packaging/verify-dmg.sh target/dist/iFocus-0.1.0-macos-arm64.dmg` to inspect the package without installing it. Development binaries have ad hoc signatures.

Open the DMG in Finder and run iFocus.pkg. The package places the binaries and two launchd templates under /opt/ifocus. Configuration and job registration are separate installation steps. For a rehearsal, use a copy of the Go database and a dedicated test bot.

1. Place the database in /opt/ifocus/data. Give the agent account access to this directory. Keep /opt/ifocus, its executables and its launchd templates root-owned.
2. Store TG_BOT_TOKEN and TG_ADMIN_IDS in /opt/ifocus/config/agent.env. Restrict the file to the agent account (mode 0600).
3. Copy com.simplemoves.ifocusd.plist from /opt/ifocus/launchd to /Library/LaunchDaemons. Set ProgramArguments.2 to the intended account's numeric UID. Set the plist owner to root:wheel and its mode to 0644. Load it with `sudo launchctl bootstrap system /Library/LaunchDaemons/com.simplemoves.ifocusd.plist`.
4. From that user's graphical session, run `/opt/ifocus/ifocus helper-status`. An authenticated daemon replies with `ifocusd ready`.
5. Copy com.simplemoves.ifocus.plist to that user's ~/Library/LaunchAgents and bootstrap the job in the user's gui launchd domain. The agent answers historical reports and domain restrictions. A local recording session is started separately with `ifocus track`.

The development build is intended for a prepared test Mac. A distributable release requires Developer ID Application signatures on the binaries and DMG, a Developer ID Installer signature on the PKG, and a stapled notarization ticket.
