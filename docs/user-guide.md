# Inlet user guide

Everything you need to use Inlet day to day. If something here is wrong or missing, [open an issue](https://github.com/MarkockiAdam/Inlet/issues).

- [Install](#install)
- [Add your accounts](#add-your-accounts)
- [The inbox: Needs you and Other](#the-inbox-needs-you-and-other)
- [Reading mail](#reading-mail)
- [Writing mail](#writing-mail)
- [Staying on top of things](#staying-on-top-of-things)
- [Folders and filters](#folders-and-filters)
- [Search](#search)
- [AI reply drafts](#ai-reply-drafts)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Updating and uninstalling](#updating-and-uninstalling)
- [Troubleshooting](#troubleshooting)
- [FAQ](#faq)

## Install

1. Download the newest `Inlet-…-mac-arm64.zip` from [Releases](https://github.com/MarkockiAdam/Inlet/releases/latest) and double-click it.
2. Drag **Inlet.app** to your Applications folder.
3. Open it. Inlet isn't signed by Apple yet, so macOS blocks it the first time. Go to **System Settings → Privacy & Security**, scroll down and click **Open Anyway**.

The download is for Apple Silicon Macs (M1 or newer). On an Intel Mac, [build it from source](building.md).

Each release lists a SHA-256 checksum. To check your download:

```bash
shasum -a 256 ~/Downloads/Inlet-*-mac-arm64.zip
```

## Add your accounts

Open **Settings** (`⌘,`) → **Add account**. Inlet tests the login before saving it. Passwords go into the macOS **Keychain**, never into a file.

| Provider | What to do |
|---|---|
| **iCloud** | Create an app-specific password at [account.apple.com](https://account.apple.com) → Sign-In and Security → App-Specific Passwords. Paste it into Inlet. |
| **Gmail** | Turn on 2-Step Verification, then create an app password at [myaccount.google.com/apppasswords](https://myaccount.google.com/apppasswords). Work accounts may have app passwords turned off by the admin. |
| **Other IMAP** | Enter your IMAP server name (port 993, SSL) and password. Inlet sends through the matching SMTP server (`imap.example.com` → `smtp.example.com`, port 587). |
| **Outlook** | Sign in with Microsoft. You sign in on Microsoft's own page and Inlet never sees your password. *Not yet tested with a real account.* |

### Outlook one-time setup

Microsoft wants every mail app to have its own app ID. It's free and takes about 5 minutes:

1. Open [Microsoft Entra → App registrations](https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade) and sign in with your Outlook account.
2. Click **New registration**. Name: Inlet. Account types: *Any Entra ID tenant + personal Microsoft accounts*.
3. Redirect URI: choose **Public client/native (mobile & desktop)** and type `http://localhost`. Click **Register**.
4. Copy the **Application (client) ID** and paste it into Inlet.

### Naming and removing accounts

In Settings you can give each account a label (like "Work"). `⌘1` … `⌘9` shows one account; `⌘0` shows all of them. Removing an account deletes its cached mail and its Keychain entry from your Mac. Nothing is deleted on the server.

## The inbox: Needs you and Other

Inlet splits incoming mail into two piles. Press `Tab` to switch.

- **Needs you:** mail from real people.
- **Other:** newsletters, receipts, notifications and no-reply senders.

How Inlet decides, in this order:

1. **Your choice.** If you moved a sender before, Inlet remembers it.
2. **People you've written to** always go to *Needs you*.
3. **Bulk-mail signals** send mail to *Other*: a `List-Unsubscribe` or `List-Id` header, `Precedence: bulk/list/junk`, `Auto-Submitted`, or a robot-looking address (`noreply`, `newsletter`, `notifications`…).
4. Everything else goes to *Needs you*.

No AI is involved, and nothing leaves your Mac. If a sender lands in the wrong pile, move it and Inlet remembers. You can undo that choice in Settings.

## Reading mail

- **Conversations:** replies are grouped. Earlier emails stack above the newest one; click one to expand it. Quoted history is folded behind `•••`.
- **Privacy:** remote images stay hidden until you click **Load images**. Tracking pixels are always removed, even after you load images. Tracking parameters (`utm_…`, `fbclid`…) and redirect wrappers (Google, Outlook Safe Links) are stripped from links.
- **Attachments:** save them with one click. Inlet never overwrites an existing file; it picks a new name instead.
- **Unsubscribe:** the small **Unsubscribe** link next to the sender appears when the email supports it. You get 5 seconds to undo. Depending on the sender, Inlet sends a one-click request ([RFC 8058](https://www.rfc-editor.org/rfc/rfc8058)), sends an unsubscribe email for you, or opens the sender's page in your browser.
- **Contacts:** save a sender, then type their name in To or Cc and Inlet fills in the address.

Inlet keeps the latest 300 inbox emails per account on your Mac. Big emails (over about 1.5 MB, usually attachments) only download their full content when you open them.

## Writing mail

- `C` writes a new email. `R`, `A` and `F` reply, reply all and forward. `⌘↵` sends.
- **Drafts** save while you type and stay on your Mac.
- **Undo send:** you have 5 seconds to take it back.
- **Attachments:** up to 20 MB in total per email.
- **Send later:** next to Send, pick *In 1 hour*, *This evening*, *Tomorrow morning*, *Monday morning* or *Pick a time…*. Scheduled emails wait in **Drafts** with a "Sends …" tag. Open one to change it.
  - Scheduled emails go out only **while Inlet is running**. If your Mac is asleep or Inlet is closed, they go out the next time Inlet runs.
  - If sending fails, you get a notification and the email stays in Drafts.
- **Remind me if nobody replies:** pick *Tomorrow*, *In 3 days* or *Next week* before sending. If nobody answers by then, the email comes back to *Needs you* tagged "No reply yet". Press `E` (Done) to clear it.

Writing is plain text for now.

## Staying on top of things

- **Instant mail:** Inlet keeps a live connection to each account (IMAP IDLE), so new mail shows up the moment it arrives. As a backup it also checks every 5 minutes. `⌘R` checks right now.
- **Notifications:** only for mail in *Needs you*.
- **Archive** (`E`): moves the email out of the inbox. Gmail: All Mail. iCloud and others: the Archive folder. `Z` undoes.
- **Snooze** (`H`): hide an email until later today, tomorrow, the weekend or next week. It comes back to the top of *Needs you* with a notification.

## Folders and filters

- Your real Gmail labels and iCloud folders show up in the sidebar and stay in sync with the server.
- `M` moves an email to a folder. You can also create a new folder there.
- **Filters** (Settings): when the sender or subject contains some text, send the email to *Needs you*, to *Other*, or move it to a folder on the server.

## Search

Press `/`. Search covers every account, works offline and is instant. It looks at the subject, sender, recipients and body text of the mail cached on your Mac.

## AI reply drafts

Inlet can draft replies with an AI model **you run yourself**. Inlet ships no model and calls no AI service on its own. It's off until you set it up.

### Set it up

1. Install a local model server. Two easy options:
   - [Ollama](https://ollama.com): install it, then run `ollama pull llama3.2` (or any model you like).
   - [LM Studio](https://lmstudio.ai): download a model and start the local server.
2. In Inlet, open **Settings → AI replies**.
3. **Server:** the address of your server's OpenAI-compatible API.
   - Ollama: `http://localhost:11434/v1`
   - LM Studio: `http://localhost:1234/v1`
4. Click **Find models** and pick one.
5. **About you** (optional): a few lines the model should know, such as your role or how you like to sign off.

Any server that speaks the OpenAI chat API works (`/models` and `/chat/completions`). There is no API key field yet, so hosted services that need a key won't work. If the server isn't on your Mac, Inlet warns you, because the email you answer would leave your Mac.

### Use it

Open an email in your inbox and press `D` (or click **Draft reply**). You can add a short instruction, like "say yes, but next week". Inlet opens the reply with the draft above the quoted email. **Read it before sending.** The model can be wrong.

### What Inlet tells the model

Inlet adds guidance so drafts fit email: reply in the sender's language and match their tone, keep it short, never make up facts (use `[placeholders]` instead), and sign with your first name. Your *About you* notes come last. The model sees the email you're answering and up to 4 earlier emails in the conversation, trimmed to keep it fast.

## Keyboard shortcuts

| Key | Does |
|---|---|
| `J` / `K` | Down / up |
| `Enter` / `Esc` | Open / back |
| `E` | Archive (or *Done* on a reminder) |
| `Z` | Undo |
| `H` | Snooze |
| `M` | Move to a folder |
| `R` / `A` / `F` | Reply / reply all / forward |
| `D` | Draft a reply with your AI model |
| `C` | Write a new email |
| `⌘↵` | Send |
| `Tab` | *Needs you* ↔ *Other* |
| `/` | Search |
| `⌘1`…`⌘9` / `⌘0` | One account / all accounts |
| `⌘R` | Check for mail |
| `⌘,` | Settings |

## Updating and uninstalling

**Update:** download the new release and replace `Inlet.app` in Applications. Your accounts, mail and settings stay.

**Uninstall:**

1. Remove your accounts in Settings (this also removes their Keychain passwords).
2. Quit Inlet and drag it to the Trash.
3. Delete the data folder: `~/Library/Application Support/app.newmail.desktop/`

The folder name says "newmail" because Inlet was first called NewMail. Keeping the old name means updates never lose your data.

## Troubleshooting

**"Inlet can't be opened" / "Apple could not verify…"**
The app isn't signed by Apple yet. Use System Settings → Privacy & Security → **Open Anyway**. You only need to do this once per install.

**Login fails for Gmail or iCloud**
Use an **app password**, not your normal password. For Gmail, 2-Step Verification must be on first. For Gmail, also check that IMAP isn't turned off in Gmail's settings.

**New mail arrives late**
Inlet waits for the server to say there's new mail. If the connection drops, it retries, waiting a bit longer each time (up to 10 minutes), and the 5-minute check still runs. `⌘R` checks right now.

**A scheduled email didn't go out**
Inlet must be running at the scheduled time. Open Inlet and it sends overdue emails within about 20 seconds. If sending failed, the email is still in Drafts.

**AI replies: "not found" or nothing happens**
Check that your model server is running. The address usually needs to end in `/v1`. Click **Find models**: if the list is empty, the address is wrong or the server is off. Large models on a slow Mac can take up to a few minutes.

**Something else**
[Open an issue](https://github.com/MarkockiAdam/Inlet/issues) with your macOS version, mail provider and Inlet version. **Never paste passwords, tokens or the contents of private emails.**

## FAQ

**Does Inlet have a server? Who can read my mail?**
No server. Your Mac talks straight to your mail provider. The only other place your mail can go is the AI server you set up yourself, and only when you ask for a draft. See [PRIVACY.md](../PRIVACY.md).

**Does it delete mail on the server?**
Archive and Move move mail on the server, as in any mail app. Removing an account from Inlet deletes only the copy on your Mac.

**Does it work with Exchange, Fastmail, Proton…?**
Anything that speaks IMAP should work as *Other IMAP*. Proton needs Proton Mail Bridge. Exchange works through Outlook sign-in where IMAP is enabled.

**Windows or Linux?**
Not yet. Inlet is built with Tauri, so it's possible later. See the [roadmap](../README.md#roadmap).

**Why is it free?**
It's a personal project, open source under the [MIT license](../LICENSE).
