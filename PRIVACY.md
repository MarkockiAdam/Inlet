# Privacy

Inlet is built so that nobody but you and your mail provider can read your mail. There is no Inlet company server, no account and no tracking.

## What Inlet stores, and where

Everything stays on your Mac.

| What | Where |
|---|---|
| Passwords and Microsoft sign-in tokens | macOS Keychain (service name `NewMail`) |
| A copy of recent mail, drafts, contacts, filters and settings | `~/Library/Application Support/app.newmail.desktop/mail.db` |
| Attachments you save | Wherever you choose |

Removing an account in Settings deletes its cached mail and its Keychain entry.

## Who Inlet talks to

| Connection | When | Why |
|---|---|---|
| Your mail provider (IMAP and SMTP) | Always | To fetch, move and send your mail |
| Microsoft sign-in (`login.microsoftonline.com`) | Outlook accounts only | To sign in. Inlet never sees your Microsoft password. |
| Unsubscribe links | Only when you click **Unsubscribe** | One-click unsubscribe sends a request to the sender's address for it |
| Remote images in an email | Only when you click **Load images** | Tracking pixels stay blocked even then |
| Your AI server | Only when you ask for an AI draft, and only if you set one up | Sends the email you're answering (and up to 4 earlier ones in the conversation) plus your *About you* notes |
| Links you open | When you click them | They open in your browser, with tracking parameters removed |

That's the full list. Inlet has **no** analytics, telemetry, crash reporting, ads or update checks.

## AI replies

Off by default. Inlet ships no AI model and has no AI provider of its own. If you point it at a server that isn't on your Mac, Inlet shows a warning, because your email would then leave your Mac. That server's own privacy policy applies to what you send it.

## Trackers

- Tracking pixels (tiny or hidden images, and known tracker hosts) are removed before an email is shown.
- Remote images are blocked until you ask.
- Tracking parameters (`utm_…`, `fbclid`…) and redirect wrappers are removed from links.

## Questions

Open an [issue](https://github.com/MarkockiAdam/Inlet/issues), or for security problems see [SECURITY.md](SECURITY.md).
