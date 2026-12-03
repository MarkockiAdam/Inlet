# How Inlet works

A tour of the code for contributors. For using the app, see the [user guide](user-guide.md).

## The big picture

```
┌──────────────────────── Your Mac ─────────────────────────┐
│                                                           │
│  ui/  (HTML + CSS + JS in a Tauri window)                 │
│     │  invoke("command")          ▲  events ("synced")    │
│     ▼                             │                       │
│  src-tauri/src/main.rs   Tauri commands, rendering, AI    │
│     ├─ sync.rs     IMAP read, SMTP send, parsing ─────────┼──▶ iCloud / Gmail / Outlook / any IMAP
│     ├─ store.rs    SQLite + FTS5 search                   │
│     ├─ rules.rs    Needs you / Other                      │
│     └─ oauth.rs    Microsoft sign-in (PKCE) ──────────────┼──▶ login.microsoftonline.com
│                                                           │
│  macOS Keychain   passwords and tokens                    │
│  mail.db          ~/Library/Application Support/          │
│                   app.newmail.desktop/                    │
└───────────────────────────────────────────────────────────┘
          optional: your own AI server (OpenAI-style API)
```

There is no Inlet server. Every network connection goes to the user's mail provider, Microsoft's sign-in page (Outlook only), or the AI server the user configured.

## Source files

| File | What it does |
|---|---|
| `ui/index.html` | All screens and all CSS. Design tokens live in `:root` (`--ink`, `--blue`, `--line`…). |
| `ui/app.js` | All UI logic. Calls Rust through `invoke()`. When there's no Tauri (a plain browser), `demoInvoke` answers with made-up mail, so the UI runs anywhere. |
| `src-tauri/src/main.rs` | Tauri commands, background threads, safe email rendering, tracker and link cleaning, AI drafts. |
| `src-tauri/src/sync.rs` | IMAP (fetch, move, archive, IDLE), SMTP sending with `lettre`, MIME parsing with `mail-parser`. |
| `src-tauri/src/store.rs` | The SQLite schema, migrations and every query. |
| `src-tauri/src/rules.rs` | The *Needs you* / *Other* decision. Plain rules, no AI. |
| `src-tauri/src/oauth.rs` | Microsoft OAuth with PKCE and a one-shot `localhost` redirect listener. |

## Background threads

All started in `main()`:

| Thread | Interval | Job |
|---|---|---|
| **Poll** | every 5 min | Full sync of every account. A safety net in case IDLE misses something. |
| **Instant mail supervisor** | every 30 s | Keeps one `watch()` thread per account alive, restarting any that ended. |
| **`watch()`** (one per account) | 25 min IDLE rounds | Opens a fresh IMAP connection, `SELECT INBOX`, IDLE. On a change it waits for any running sync, then syncs and emits `synced`. Errors back off from 15 s to 10 min. Servers without IDLE just sleep. |
| **Send later** | every 20 s | `send_due`: sends drafts whose `send_at` has passed. |

A shared lock makes sure only one sync runs at a time.

## Sync

- Per account, Inlet keeps the newest **300** inbox emails (`WINDOW`) and **200** per folder (`FOLDER_WINDOW`).
- Emails up to **1.5 MB** are fetched in full. Bigger ones get headers only; the body loads when opened.
- `UIDVALIDITY` is stored per account. If the server resets it, the cache for that account is rebuilt.
- After each sync, `store` runs:
  - **filters** (some move mail on the server),
  - **follow-ups** ("remind me if nobody replies"),
  - **snooze wake-ups**, which come back with a notification.
- Special folders (Sent, Archive, All Mail) are found by their IMAP special-use flag first, then by common names.

## Sending

- SMTP with STARTTLS on port 587. iCloud, Gmail and Outlook have known hosts. For other IMAP accounts the SMTP host is guessed: `imap.x.com` → `smtp.x.com`.
- Outlook uses XOAUTH2 with the Microsoft token. Everyone else uses the app password.
- **Undo send** is in the UI: the send waits 5 seconds.
- **Send later** stores `send_at` on the draft. `send_due` clears `send_at` *before* sending, so a crash can never send twice. On success the draft is deleted. On failure it stays in Drafts and a notification appears.
- `send` returns the new Message-ID. If the user asked for a reminder, it's saved in `followups`.

## Showing an email safely

1. HTML is cleaned with [ammonia](https://github.com/rust-ammonia/ammonia): no scripts, no forms, no event handlers.
2. Tracking pixels are removed: tiny or hidden remote images, and known tracker hosts.
3. Links lose tracking parameters (`utm_*`, `fbclid`…) and redirect wrappers (Google, Outlook Safe Links) are unwrapped.
4. The result is shown in a sandboxed `<iframe>` with a strict Content Security Policy. Remote images are blocked until the user clicks **Load images**.

## Needs you vs Other

`rules::classify`, in order:

1. The user's saved choice for this sender (`sender_rules`).
2. Someone the user has emailed (from Sent, or a saved contact) → *Needs you*.
3. `List-Unsubscribe` / `List-Id`, `Precedence: bulk|list|junk`, `Auto-Submitted` other than `no` → *Other*.
4. A robot-looking address (`noreply`, `newsletter`, `notifications`, `marketing`…) → *Other*.
5. Otherwise → *Needs you*.

## Conversations

Each email gets a `thread` key: the first Message-ID in its `References` header (with `In-Reply-To` folded in), or its own Message-ID. Lists group by `thread`; Archive, Move and Snooze apply to the whole conversation.

## AI reply drafts

- Talks to any OpenAI-compatible server: `GET {url}/models` and `POST {url}/chat/completions` (temperature 0.4, no streaming, 180 s timeout).
- The system prompt (`ai_prompt`) sets the rules: sender's language and tone, short, no invented facts (`[placeholders]`), sign with the user's first name. The user's *About you* notes come last.
- The thread (`ai_thread`): up to 4 earlier emails at 1,500 characters each, the latest at 6,000, with `>` quote lines removed.
- `<think>` blocks from reasoning models are stripped (`ai_clean`).
- Settings live in the `settings` table (`ai_url`, `ai_model`, `ai_notes`).

## The database

One SQLite file in WAL mode: `~/Library/Application Support/app.newmail.desktop/mail.db`. Schema version is in `store::VERSION`. New columns are added with `ALTER TABLE … ADD COLUMN`, whose error is ignored if the column already exists. That keeps old databases working without a migration framework.

| Table | Holds |
|---|---|
| `accounts` | Email, provider, IMAP host/port, `uidvalidity`, display name, label |
| `messages` | Cached emails: headers, preview, body, flags, attachments list, `snooze_until`, `unsub`, `thread` |
| `messages_fts` | FTS5 full-text index over subject, sender, recipients and text, kept in sync by triggers |
| `folders` | The user's server folders per account |
| `filters` | `from`/`subject` contains → `needs`, `other` or `folder:<name>` |
| `sender_rules` | The user's per-sender pile choice |
| `contacts` | Everyone the user wrote to, plus saved contacts with names |
| `followups` | "Remind me if nobody replies" until the sent copy syncs |
| `drafts` | Drafts with attachments (base64), `send_at`, `remind_at` |
| `settings` | Small key/value preferences (AI server) |

Passwords and tokens are **never** in this database. They live in the Keychain under the service name `NewMail`.

## Names that must not change

The app was first called NewMail. Two names keep it on purpose:

- Bundle identifier `app.newmail.desktop`: changing it moves the data folder, so users lose their cache.
- Keychain service `NewMail` (`KEYCHAIN` in `main.rs`): changing it loses every saved password.

## Tests

`cargo test` in `src-tauri/`. Tests sit in a `tests` module at the bottom of each file and cover parsing, rules, link cleaning, rendering, the database (threads, snooze, follow-ups, drafts, scheduling) and the AI prompt. CI runs them on macOS for every push and pull request, and checks that `ui/app.js` parses.
