# Four standout features — plan

Rule: reuse what's there. No new crates, no new screens.

## 1. Block email tracking
- **Today:** all remote images are already blocked until you press "Load images".
- **Gap:** "Load images" also loads the spy pixels.
- **Build:** `strip_trackers()` in `render()` (main.rs) removes tracker `<img>` tags always, even after Load images:
  - remote images sized 0/1 px or hidden (`display:none`)
  - known tracker hosts (Mailtrack, Mixmax, Yesware, SendGrid/Mailchimp open pixels…)
- `Opened.trackers` = how many were removed. If an email's only remote image was a tracker, the "Load images" nag disappears.
- **Design:** one quiet privacy line with a shield: "Blocked 1 tracker · images hidden · Load images".
- Skipped: link-click tracking (rewriting links). Add if people ask.

## 2. One-click unsubscribe
- **Parse** `List-Unsubscribe` + `List-Unsubscribe-Post` into a new `messages.unsub` column:
  - `post:https://…` → one-click: a silent POST, done (RFC 8058)
  - `mailto:…` → we send the "unsubscribe" email for you
  - `https://…` → opens the page in your browser
  - `''` → none. `NULL` = old cache: filled the next time you open it.
- **Command** `unsubscribe(id)`.
- **Design:** a small "Unsubscribe" next to the sender's address. Click → toast with Undo for 5 s, then it happens.

## 3. Remind me if nobody replies
- **Compose:** a "Remind me" button next to Send opens the existing menu: Tomorrow / In 3 days / Next week.
- **Send** returns the email's Message-ID. Saved in `followups(msg_id, due)`.
- **After each sync** (store `apply_followups`):
  1. a reply arrived (an inbox email whose References mention it) → reminder dropped
  2. the sent copy has synced → the reminder moves onto it as `snooze_until` (reuses Snooze)
  3. due → existing `wake_snoozed` brings it back + notification "No reply yet"
- Due reminders show at the top of **Needs you**, waiting ones in **Snoozed**. Tag "No reply yet". Press E / "Done" to clear.

## 4. Conversations
- **Thread key:** new `messages.thread` = first id in References (the conversation's first email), else its own Message-ID. Old cache filled with one SQL update. In-Reply-To is folded into References at parse.
- **List:** rows grouped per conversation (newest shows), with a count. Not in Search or Snoozed.
- **Actions:** Archive / Move / Snooze apply to every email of the conversation in that list.
- **Reading:** earlier emails (inbox + your sent replies) stack as one-line cards above the newest. Click to expand.
- **Quoted text** ("On … wrote:", Gmail/Apple quotes, Polish "pisze:") folds behind a small "•••" button.
- ponytail: threads without References (only In-Reply-To) group per parent, not per root. Fine for most mail.
