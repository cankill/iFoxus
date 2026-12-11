# Installing a development build

Run `packaging/build-dmg.sh 0.1.0 target/dist` on an Apple Silicon Mac with Xcode command line tools and Rust. Check the digest in the output directory with `shasum -a 256 -c iFocus-0.1.0-macos-arm64.dmg.sha256`. Run `packaging/verify-dmg.sh target/dist/iFocus-0.1.0-macos-arm64.dmg` to inspect the package without installing it. Development binaries have ad hoc signatures.

Open the DMG in Finder and run iFocus.pkg. The package places the binaries and two launchd templates under /opt/ifocus. Configuration and job registration are separate installation steps. For a rehearsal, use a copy of the Go database and a dedicated test bot.

1. Place the database in /opt/ifocus/data. Give the agent account access to this directory. Keep /opt/ifocus, its executables and its launchd templates root-owned.
2. Store TG_BOT_TOKEN and TG_ADMIN_IDS in /opt/ifocus/config/agent.env. Restrict the file to the agent account (mode 0600).
3. Copy com.simplemoves.ifocusd.plist from /opt/ifocus/launchd to /Library/LaunchDaemons. Set ProgramArguments.2 to the intended account's numeric UID. Set the plist owner to root:wheel and its mode to 0644. Load it with `sudo launchctl bootstrap system /Library/LaunchDaemons/com.simplemoves.ifocusd.plist`.
4. From that user's graphical session, run `/opt/ifocus/ifocus helper-status`. An authenticated daemon replies with `ifocusd ready`.
5. Copy com.simplemoves.ifocus.plist to that user's ~/Library/LaunchAgents and bootstrap the job in the user's gui launchd domain. The agent answers historical reports and domain restrictions. As the GUI user, choose automatic foreground app timing with `/opt/ifocus/ifocus recording /opt/ifocus/data apps`, or choose `activity` to include aggregate keyboard and mouse activity. The choice takes effect while running and survives login. Choose `off` to stop and flush the session. The default is off.

## Signing for managed Macs

On the release Mac run `packaging/create-local-identity.sh` once. It creates or reuses the **iFocus Local Signing** certificate in the user's default keychain and prints the SHA-256 of its DER certificate. Save that fingerprint in the controller's private deployment configuration. The key stays in Keychain. On first use macOS may request permission for codesign to use it.

```bash
export IFOCUS_SIGNER_SHA256="$(packaging/create-local-identity.sh)"
packaging/sign-release.sh 0.1.0 target/dist/local
packaging/verify-dmg.sh target/dist/local/iFocus-0.1.0-macos-arm64.dmg "$IFOCUS_SIGNER_SHA256"
```

The two executables and the DMG carry native macOS code signatures. The flat PKG is an unsigned payload inside the signed image. Salt verifies the image digest, the independently configured publisher fingerprint and both binaries before invoking Apple's installer. This is a managed distribution without Apple notarization. Finder on another Mac may block a downloaded image. The ordinary macOS privacy prompts still apply to installed programs.

## Tagged releases

The GitHub workflow builds on Apple Silicon. For signing from CI, provision a PKCS#12 of the authorized signing identity using the repository secrets `IFOCUS_CERTIFICATES` (base64) and `IFOCUS_CERT_PASSWORD`, and set `IFOCUS_SIGNER_SHA256` as a repository variable. The workflow imports the identity into a temporary keychain and verifies the signatures before publishing the image, checksum and public certificate. The same release can be signed locally while keeping the private key on the build Mac. Pin the certificate through an independent channel before trusting a download. Retain the signing identity across updates and deliberately update the Salt pin when rotating keys.
