# Contributing to Inlet

Thanks for wanting to help! Inlet is small on purpose, so a few guidelines keep it that way.

## The one rule

**Simplicity is the highest form of sophistication.** Before adding something, ask:

1. Does this need to exist at all?
2. Does the codebase already have a way to do it?
3. Can the standard library or the platform do it?
4. Only then: the smallest change that works.

Prefer deleting code to adding it. No new dependencies for what a few lines can do.

## Getting started

```bash
git clone https://github.com/MarkockiAdam/Inlet.git
cd Inlet/src-tauri
cargo test
cargo tauri dev
```

The screens in `ui/` also run in any browser with demo mail (`cd ui && python3 -m http.server 8765`). That's the quickest way to work on design.

New here? [How it works](docs/architecture.md) is a short tour of the code, and [building.md](docs/building.md) covers builds and releases.

## Making a change

- **One idea per pull request.** Small PRs get reviewed fast.
- **Tests:** logic changes (parsing, sorting, sync, the database) come with a test in the same file's `tests` module. Run `cargo test` before you push.
- **Demo mode:** if you add a Tauri command, add it to `demoInvoke` in `ui/app.js` too, so the browser demo keeps working.
- **Style:** `cargo fmt` for Rust. In the UI, plain JavaScript and CSS with the existing tokens (`--ink`, `--blue`, `--line`…).
- **Comments** explain *why*, in plain English.

## Design principles

- Keyboard actions never animate. They must feel instant.
- Motion uses ease-out, stays under 300 ms, and respects *Reduce motion*.
- Pressed buttons shrink slightly (`scale(0.97)`).
- Dark mode, reduced transparency and narrow windows must all still work.
- Words in the UI are short and human. "Needs you", not "Priority inbox".

## Privacy is not negotiable

- No telemetry, analytics or crash reporting that phones home.
- No server of our own. Mail goes straight between the Mac and the provider.
- Secrets live in the Keychain only.
- Remote content in emails stays blocked unless the user asks.

## A note on names

The app was first called NewMail. The bundle identifier (`app.newmail.desktop`) and the Keychain service name (`NewMail`) keep that name on purpose: changing them would make existing installs lose their mail cache and saved passwords.

## Changelog

Add a line under **Unreleased** in [CHANGELOG.md](CHANGELOG.md) for anything a user would notice.

## Reporting bugs

Open an [issue](https://github.com/MarkockiAdam/Inlet/issues) with what you did, what you expected and what happened. **Never paste passwords, tokens or the contents of private emails.**

By taking part you agree to the [code of conduct](CODE_OF_CONDUCT.md).
