<p align="center">
  <img src="docs/branding/inlet-icon.png" width="128" height="128" alt="Inlet icon: a paper boat folded from an airmail letter">
</p>

<h1 align="center">Inlet</h1>

<p align="center">
  A calm, private email app for Mac.<br>
  One inbox for all your accounts. Your Mac talks straight to your mail provider, with no server in between.
</p>

<p align="center">
  <a href="https://github.com/MarkockiAdam/Inlet/actions/workflows/ci.yml"><img src="https://github.com/MarkockiAdam/Inlet/actions/workflows/ci.yml/badge.svg" alt="Tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-macOS-lightgrey.svg" alt="macOS">
</p>

---

## Why Inlet

Most email apps either send your mail through their own servers or bury you in features. Inlet does neither.

- **No middleman.** Inlet speaks IMAP and SMTP directly to Gmail, iCloud and any other provider. Your mail never touches our servers, because there are none.
- **Two piles, not twenty.** *Needs you* holds mail from real people. *Other* holds newsletters, receipts and no-reply senders.
- **Private by default.** Tracking pixels are removed, link click-tracking is stripped, and remote images wait until you ask.
- **Fast and keyboard-first.** Instant search across every account, even offline, and a shortcut for everything.

## Features

| | |
|---|---|
| **Unified inbox** | iCloud, Gmail and any IMAP account in one list, split into *Needs you* and *Other* |
| **Instant mail** | New mail shows up the moment it arrives (IMAP IDLE push), no waiting for the next check |
| **Conversations** | Replies grouped together; quoted history folded behind `•••` |
| **Folders & filters** | Your real Gmail/iCloud folders, kept in sync. Filters that sort or move mail on the server |
| **Snooze** | Hide an email until later today, tomorrow, the weekend or next week |
| **Remind me if nobody replies** | Sent mail comes back to *Needs you* if there's no answer |
| **Undo send** | 5 seconds to take it back |
| **Send later** | In an hour, this evening, tomorrow morning, Monday, or a time you pick. It goes out on its own while Inlet runs |
| **AI reply drafts** | Bring your own model (Ollama, LM Studio, any OpenAI-style server). Inlet adds the guidance: your language and tone, short, no made-up facts. Press `D` |
| **One-click unsubscribe** | Uses the standard [RFC 8058](https://www.rfc-editor.org/rfc/rfc8058) header when the sender supports it |
| **Tracker blocking** | Spy pixels removed; tracking parameters stripped from links |
| **Contacts** | Save a sender, then type their name in To or Cc and Inlet fills in the address |
| **Attachments** | Receive, save, send and forward (up to 20 MB) |
| **Drafts** | Saved while you type, kept on your Mac |
| **Notifications** | Only for mail that needs you |
| **Dark mode** | Follows your Mac |

## Install

1. Download **[the latest release](https://github.com/MarkockiAdam/Inlet/releases/latest)** (`Inlet-…-mac-arm64.zip`) and double-click it.
2. Drag **Inlet.app** to Applications.
3. Open it. Inlet isn't signed by Apple yet, so the first time go to **System Settings → Privacy & Security → Open Anyway**.

The download is for Apple Silicon Macs (M1 or newer). On an Intel Mac, or if you'd rather build it yourself, see **[Building from source](docs/building.md)**.

### Adding an account

| Account | What you need |
|---|---|
| **iCloud** | An app-specific password: account.apple.com → Sign-In and Security → App-Specific Passwords |
| **Gmail** | 2-Step Verification on, then an app password at myaccount.google.com/apppasswords |
| **Other IMAP** | Your server name and password |
| **Outlook** | Sign in with Microsoft. One-time setup: a free app ID from Microsoft (steps are shown in the app). *Not yet tested with a real account.* |

Inlet checks the password works before saving it. Passwords go to the macOS **Keychain**, never into a file. Step-by-step help, including Outlook setup, is in the [user guide](docs/user-guide.md#add-your-accounts).

## Documentation

| | |
|---|---|
| [User guide](docs/user-guide.md) | Every feature, AI replies setup, troubleshooting and FAQ |
| [Privacy](PRIVACY.md) | What Inlet stores and who it talks to |
| [How it works](docs/architecture.md) | Code tour: threads, sync, rendering, database |
| [Building and releasing](docs/building.md) | Build from source, develop, make a release |
| [Changelog](CHANGELOG.md) | What changed in each version |
| [Getting help](SUPPORT.md) | Where to ask |

## Keyboard

| Key | Does |
|---|---|
| `J` / `K` | Down / up |
| `Enter` / `Esc` | Open / back |
| `E` | Archive (or *Done* on a reminder) · `Z` undo |
| `H` | Snooze |
| `M` | Move to a folder |
| `R` / `A` / `F` | Reply / reply all / forward |
| `D` | Draft a reply with your AI model |
| `C` | Write a new email · `⌘↵` send |
| `Tab` | *Needs you* ↔ *Other* |
| `/` | Search everything |
| `⌘1`…`⌘9` / `⌘0` | One account / all accounts |
| `⌘R` | Check for mail (new mail also arrives on its own) |
| `⌘,` | Settings |

## How it works

```
ui/            Screens: plain HTML, CSS and JavaScript. No framework, no build step.
src-tauri/
  src/main.rs   Tauri commands, safe email rendering, link cleaning
  src/sync.rs   IMAP sync, SMTP send, email parsing
  src/store.rs  SQLite + full-text search (FTS5), conversations, snooze, reminders
  src/rules.rs  The Needs you / Other rules
  src/oauth.rs  Microsoft sign-in (PKCE)
docs/          Design notes and plans
```

- **Storage:** mail is cached in SQLite on your Mac (`~/Library/Application Support/app.newmail.desktop/`). Passwords live in the Keychain.
- **Email display:** HTML is cleaned with [ammonia](https://github.com/rust-ammonia/ammonia) and shown in a sandboxed frame. Scripts never run, and remote content is blocked by a strict Content Security Policy.
- **Sorting:** *Needs you* vs *Other* uses mail headers (`List-Unsubscribe`, `Precedence`, no-reply senders) and whether you've ever written to the sender. There's no AI and nothing leaves your Mac.
- **AI replies:** off until you add your own model in Settings. Inlet ships no model and calls no AI service. The email you're answering goes only to the server you set, which is usually on your own Mac.

## Development

```bash
cd src-tauri
cargo test                # Rust tests
cargo tauri dev           # run the app with live reload
```

**Try the screens in a browser.** `ui/` runs on its own with made-up demo mail. No account is needed and nothing is sent.

```bash
cd ui && python3 -m http.server 8765
# open http://localhost:8765
```

## Roadmap

- [ ] Rich text when writing
- [ ] Signed and notarized download
- [ ] Windows and Linux

Questions and ideas are welcome in [Discussions](https://github.com/MarkockiAdam/Inlet/discussions), bug reports in [Issues](https://github.com/MarkockiAdam/Inlet/issues).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md). The short version: keep it simple. *Simplicity is the highest form of sophistication.*

## Security

Found a security problem? Please don't open a public issue. See [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © Adam Markocki
