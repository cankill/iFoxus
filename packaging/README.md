# Installing a development build

Run `packaging/build-dmg.sh 0.1.0 target/dist` on an Apple Silicon Mac with Xcode command line tools and Rust. Check the digest in the output directory with `shasum -a 256 -c iFocus-0.1.0-macos-arm64.dmg.sha256`. Run `packaging/verify-dmg.sh target/dist/iFocus-0.1.0-macos-arm64.dmg` to inspect the package without installing it. Development binaries have ad hoc signatures.

Open the DMG in Finder and run iFocus.pkg. The package places the binaries and two launchd templates under /opt/ifocus. Configuration and job registration are separate installation steps. For a rehearsal, use a copy of the Go database and a dedicated test bot.

1. Place the database in /opt/ifocus/data. Give the agent account access to this directory. Keep /opt/ifocus, its executables and its launchd templates root-owned.
2. Store TG_BOT_TOKEN and TG_ADMIN_IDS in /opt/ifocus/config/agent.env. Restrict the file to the agent account (mode 0600).
3. Copy com.simplemoves.ifocusd.plist from /opt/ifocus/launchd to /Library/LaunchDaemons. Set ProgramArguments.2 to the intended account's numeric UID. Set the plist owner to root:wheel and its mode to 0644. Load it with `sudo launchctl bootstrap system /Library/LaunchDaemons/com.simplemoves.ifocusd.plist`.
4. From that user's graphical session, run `/opt/ifocus/ifocus helper-status`. An authenticated daemon replies with `ifocusd ready`.
5. Copy com.simplemoves.ifocus.plist to that user's ~/Library/LaunchAgents and bootstrap the job in the user's gui launchd domain. The agent answers historical reports and domain restrictions. As the GUI user, choose automatic foreground app timing with `/opt/ifocus/ifocus recording /opt/ifocus/data apps`, or choose `activity` to include aggregate keyboard and mouse activity. The choice takes effect while running and survives login. Choose `off` to stop and flush the session. The default is off.

The development build is intended for a prepared test Mac. A distributable release requires Developer ID Application signatures on the binaries and DMG, a Developer ID Installer signature on the PKG, and a stapled notarization ticket.

## Tagged releases

The GitHub release workflow accepts tags of the form `v1.0.0-rc.1` or `v1.0.0`. It tests and compiles on an arm64 runner before importing signing material into a temporary keychain. It publishes the DMG and its post-stapling SHA-256 file after checking notarization, signatures and package contents. RC tags create prereleases.

Set repository secrets `IFOCUS_CERTIFICATES` (base64 PKCS#12 containing the Developer ID Application and Developer ID Installer identities and keys), `IFOCUS_CERT_PASSWORD`, and `IFOCUS_NOTARY_KEY` (base64 App Store Connect team API private key). Set repository variables `IFOCUS_APP_IDENTITY` and `IFOCUS_PKG_IDENTITY` to the complete certificate names, and `IFOCUS_NOTARY_KEY_ID` and `IFOCUS_NOTARY_ISSUER` to the API key ID and issuer. Restrict release-tag creation to maintainers with signing authority.
