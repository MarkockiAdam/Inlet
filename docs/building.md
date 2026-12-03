# Building and releasing Inlet

## Build from source

**You need:** macOS, [Rust](https://rustup.rs) (stable) and the Tauri CLI. It works on Apple Silicon and Intel Macs.

```bash
cargo install tauri-cli --version "^2"
git clone https://github.com/MarkockiAdam/Inlet.git
cd Inlet/src-tauri
cargo tauri build --bundles app
```

The app is at `src-tauri/target/release/bundle/macos/Inlet.app`. Drag it to Applications. The first build takes a few minutes; later builds are faster.

## Develop

```bash
cd src-tauri
cargo test          # Rust tests
cargo tauri dev     # run the app with live reload
cargo fmt           # format Rust code
cargo clippy        # lint
```

### The browser demo

`ui/` runs on its own in any browser, with made-up demo mail. No account is needed and nothing is sent. It's the fastest way to work on screens and design.

```bash
cd ui && python3 -m http.server 8765
# open http://localhost:8765
```

When you add a Tauri command, add a matching case to `demoInvoke` in `ui/app.js` so the demo keeps working.

## Make a release

Maintainers only. Releases are built on a Mac and uploaded by hand.

1. Bump the version in `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`, then run `cargo build` to update `Cargo.lock`.
2. Add the release to [CHANGELOG.md](../CHANGELOG.md).
3. Run `cargo test` and build:
   ```bash
   cd src-tauri && cargo tauri build --bundles app
   ```
4. Check the signature. The app is signed ad hoc (`"signingIdentity": "-"`), so downloaded copies can be opened with *Open Anyway*:
   ```bash
   codesign -v --strict target/release/bundle/macos/Inlet.app
   ```
5. Zip it without macOS extra attributes:
   ```bash
   ditto -c -k --norsrc --noextattr --keepParent target/release/bundle/macos/Inlet.app Inlet-X.Y.Z-mac-arm64.zip
   shasum -a 256 Inlet-X.Y.Z-mac-arm64.zip
   ```
6. Commit `Release X.Y.Z`, tag `vX.Y.Z`, push both.
7. Create the GitHub release with the zip, the SHA-256 and the changelog notes:
   ```bash
   gh release create vX.Y.Z Inlet-X.Y.Z-mac-arm64.zip --title "Inlet X.Y.Z" --notes-file notes.md
   ```

### Never change

- `identifier` in `tauri.conf.json` stays `app.newmail.desktop`.
- `KEYCHAIN` in `main.rs` stays `"NewMail"`.

Changing either makes existing users lose their mail cache or saved passwords. See [architecture.md](architecture.md#names-that-must-not-change).
