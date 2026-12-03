//! Local mail storage: one SQLite file on your Mac. Search uses SQLite's built-in FTS5.
//! The mail tables are a cache of the server: safe to drop and re-download.

use crate::rules::{classify, Signals};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashSet;

const VERSION: i64 = 3;

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS accounts (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  provider TEXT NOT NULL,
  host TEXT NOT NULL,
  port INTEGER NOT NULL,
  uidvalidity INTEGER NOT NULL DEFAULT 0,
  name TEXT,
  label TEXT -- what you call this inbox, e.g. "Work"
);
CREATE TABLE IF NOT EXISTS folders ( -- your own folders on the server (Gmail labels, iCloud folders)
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  PRIMARY KEY (account_id, name)
);
CREATE TABLE IF NOT EXISTS filters (
  id INTEGER PRIMARY KEY,
  field TEXT NOT NULL,        -- 'from' or 'subject'
  value TEXT NOT NULL,        -- matches when it contains this, any case
  account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE, -- set for folder targets
  target TEXT NOT NULL        -- 'needs', 'other', or 'folder:<name>'
);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,            -- 'inbox' or 'sent'
  folder TEXT NOT NULL,          -- server folder name
  uidvalidity INTEGER NOT NULL,
  uid INTEGER NOT NULL,
  box TEXT NOT NULL,             -- inbox only: 'needs' or 'other'
  from_name TEXT NOT NULL,
  from_addr TEXT NOT NULL,
  to_addr TEXT NOT NULL,
  cc_addr TEXT NOT NULL,
  subject TEXT NOT NULL,
  preview TEXT NOT NULL,
  date INTEGER NOT NULL,
  seen INTEGER NOT NULL,
  html TEXT,
  text TEXT NOT NULL,
  body_loaded INTEGER NOT NULL,
  has_list INTEGER NOT NULL,
  precedence TEXT,
  auto_sub TEXT,
  msg_id TEXT,
  refs TEXT,
  reply_to TEXT,
  files TEXT NOT NULL DEFAULT '[]', -- attachments: [{name, size, mime}]
  has_files INTEGER NOT NULL DEFAULT 0,
  snooze_until INTEGER NOT NULL DEFAULT 0, -- unix time hidden until; negative once it came back
  unsub TEXT,   -- how to unsubscribe: 'post:<https>' (one click), 'mailto:…', 'https://…', '' none, NULL not read yet
  thread TEXT,  -- the conversation: Message-ID of its first email
  UNIQUE(account_id, kind, uid)
);
CREATE INDEX IF NOT EXISTS messages_by_date ON messages(kind, box, date DESC);
CREATE INDEX IF NOT EXISTS messages_by_thread ON messages(thread);
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  subject, from_name, from_addr, to_addr, text, content='messages', content_rowid='id'
);
CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, subject, from_name, from_addr, to_addr, text)
  VALUES (new.id, new.subject, new.from_name, new.from_addr, new.to_addr, new.text);
END;
CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, subject, from_name, from_addr, to_addr, text)
  VALUES ('delete', old.id, old.subject, old.from_name, old.from_addr, old.to_addr, old.text);
END;
CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF subject, from_name, from_addr, to_addr, text ON messages BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, subject, from_name, from_addr, to_addr, text)
  VALUES ('delete', old.id, old.subject, old.from_name, old.from_addr, old.to_addr, old.text);
  INSERT INTO messages_fts(rowid, subject, from_name, from_addr, to_addr, text)
  VALUES (new.id, new.subject, new.from_name, new.from_addr, new.to_addr, new.text);
END;
-- Real people: everyone you wrote to (from Sent), plus the ones you saved (with the name you gave them).
CREATE TABLE IF NOT EXISTS contacts (addr TEXT PRIMARY KEY, name TEXT, saved INTEGER NOT NULL DEFAULT 0);
-- "Remind me if nobody replies", until the sent copy syncs; then it rides on that email's snooze_until.
CREATE TABLE IF NOT EXISTS followups (msg_id TEXT PRIMARY KEY, due INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sender_rules (addr TEXT PRIMARY KEY, box TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS drafts (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  to_addr TEXT NOT NULL,
  cc_addr TEXT NOT NULL,
  subject TEXT NOT NULL,
  body TEXT NOT NULL,
  reply_to_id INTEGER,
  updated INTEGER NOT NULL,
  files TEXT NOT NULL DEFAULT '[]', -- attachments with their data: [{name, mime, data (base64)}]
  send_at INTEGER,  -- Send later: when to send it (NULL = just a draft)
  remind_at INTEGER -- with Send later: "remind me if nobody replies" by then
);
-- Small preferences, like the AI reply server.
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"#;

pub fn open(path: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < VERSION {
        // Older mail cache: drop it, it re-downloads. Accounts, contacts and your sender choices stay.
        db.execute_batch(
            "DROP TRIGGER IF EXISTS messages_ai; DROP TRIGGER IF EXISTS messages_ad; DROP TRIGGER IF EXISTS messages_au;
             DROP TABLE IF EXISTS messages_fts; DROP TABLE IF EXISTS messages;",
        )?;
        db.execute("ALTER TABLE accounts ADD COLUMN name TEXT", []).ok(); // already there on new databases
        db.execute("ALTER TABLE drafts ADD COLUMN files TEXT NOT NULL DEFAULT '[]'", []).ok();
    }
    // Added later without dropping the cache (a no-op on new databases).
    db.execute("ALTER TABLE messages ADD COLUMN snooze_until INTEGER NOT NULL DEFAULT 0", []).ok();
    db.execute("ALTER TABLE accounts ADD COLUMN label TEXT", []).ok();
    db.execute("ALTER TABLE messages ADD COLUMN unsub TEXT", []).ok();
    db.execute("ALTER TABLE messages ADD COLUMN thread TEXT", []).ok();
    db.execute("ALTER TABLE contacts ADD COLUMN name TEXT", []).ok();
    db.execute("ALTER TABLE contacts ADD COLUMN saved INTEGER NOT NULL DEFAULT 0", []).ok();
    db.execute("ALTER TABLE drafts ADD COLUMN send_at INTEGER", []).ok();
    db.execute("ALTER TABLE drafts ADD COLUMN remind_at INTEGER", []).ok();
    db.execute_batch(SCHEMA)?;
    // Mail cached before conversations: its thread comes from the References it already has.
    db.execute(
        "UPDATE messages SET thread = CASE WHEN COALESCE(refs, '') != '' THEN substr(refs, 1, instr(refs || ' ', ' ') - 1) ELSE msg_id END
         WHERE thread IS NULL AND (COALESCE(refs, '') != '' OR msg_id IS NOT NULL)",
        [],
    )?;
    db.execute_batch(&format!("PRAGMA user_version = {VERSION}"))?;
    Ok(db)
}

#[derive(Serialize, Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub provider: String,
    pub host: String,
    pub port: u16,
    pub name: Option<String>,
    pub label: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct Row {
    pub id: i64,
    pub account_id: i64,
    pub provider: String,
    pub kind: String,
    pub from_name: String,
    pub from_addr: String,
    pub to_addr: String,
    pub subject: String,
    pub preview: String,
    pub date: i64,
    pub seen: bool,
    #[serde(rename = "box")]
    pub box_: String,
    pub has_files: bool,
    /// Unix time the email comes back, or 0.
    pub snooze_until: i64,
    /// Emails of this conversation in the list (1 = just this one).
    pub count: i64,
    /// Their ids (not your sent ones), so Archive, Move and Snooze take the whole conversation.
    pub ids: Vec<i64>,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    let ids: Option<String> = r.get(15)?;
    Ok(Row {
        id: r.get(0)?, account_id: r.get(1)?, provider: r.get(2)?, kind: r.get(3)?, from_name: r.get(4)?, from_addr: r.get(5)?,
        to_addr: r.get(6)?, subject: r.get(7)?, preview: r.get(8)?, date: r.get(9)?, seen: r.get(10)?, box_: r.get(11)?,
        has_files: r.get(12)?, snooze_until: r.get(13)?, count: r.get(14)?,
        ids: ids.unwrap_or_default().split(',').filter_map(|i| i.parse().ok()).collect(),
    })
}

/// A parsed email, ready to save.
pub struct NewMsg {
    pub uid: u32,
    pub from_name: String,
    pub from_addr: String,
    pub to_addr: String,
    pub cc_addr: String,
    pub subject: String,
    pub preview: String,
    pub date: i64,
    pub seen: bool,
    pub html: Option<String>,
    pub text: String,
    pub body_loaded: bool,
    pub has_list: bool,
    pub precedence: Option<String>,
    pub auto_sub: Option<String>,
    pub msg_id: Option<String>,
    pub refs: Option<String>,
    pub reply_to: Option<String>,
    pub files: String,
    pub has_files: bool,
    pub unsub: String,
}

/// Where a message lives on the server.
pub struct Place<'a> {
    pub account_id: i64,
    pub kind: &'a str,
    pub folder: &'a str,
    pub uidvalidity: u32,
}

// ---------- Accounts ----------

pub fn add_account(db: &Connection, email: &str, provider: &str, host: &str, port: u16) -> rusqlite::Result<i64> {
    db.execute(
        "INSERT INTO accounts(email, provider, host, port) VALUES (?1, ?2, ?3, ?4)",
        params![email, provider, host, port],
    )?;
    Ok(db.last_insert_rowid())
}

pub fn accounts(db: &Connection) -> rusqlite::Result<Vec<Account>> {
    let mut st = db.prepare("SELECT id, email, provider, host, port, name, label FROM accounts ORDER BY id")?;
    let rows = st.query_map([], |r| {
        Ok(Account { id: r.get(0)?, email: r.get(1)?, provider: r.get(2)?, host: r.get(3)?, port: r.get(4)?, name: r.get(5)?, label: r.get(6)? })
    })?;
    rows.collect()
}

pub fn account(db: &Connection, id: i64) -> rusqlite::Result<Account> {
    accounts(db)?.into_iter().find(|a| a.id == id).ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// Name an inbox ("Work", "Personal"). Empty goes back to the email address.
pub fn rename_account(db: &Connection, id: i64, label: &str) -> rusqlite::Result<()> {
    let label = label.trim();
    db.execute("UPDATE accounts SET label = NULLIF(?2, '') WHERE id = ?1", params![id, label]).map(|_| ())
}

// ---------- Folders and filters ----------

pub fn set_folders(db: &Connection, account_id: i64, names: &[String]) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute("DELETE FROM folders WHERE account_id = ?1", [account_id])?;
    for n in names {
        tx.execute("INSERT OR IGNORE INTO folders(account_id, name) VALUES (?1, ?2)", params![account_id, n])?;
    }
    // A folder deleted or renamed on the server takes its mail with it here too.
    tx.execute(
        "DELETE FROM messages WHERE account_id = ?1 AND kind LIKE 'folder:%'
           AND substr(kind, 8) NOT IN (SELECT name FROM folders WHERE account_id = ?1)",
        [account_id],
    )?;
    tx.commit()
}

pub fn add_folder(db: &Connection, account_id: i64, name: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR IGNORE INTO folders(account_id, name) VALUES (?1, ?2)", params![account_id, name]).map(|_| ())
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Folder {
    pub account_id: i64,
    pub name: String,
}

pub fn folders(db: &Connection) -> rusqlite::Result<Vec<Folder>> {
    db.prepare("SELECT account_id, name FROM folders ORDER BY account_id, lower(name)")?
        .query_map([], |r| Ok(Folder { account_id: r.get(0)?, name: r.get(1)? }))?
        .collect()
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Filter {
    pub id: i64,
    pub field: String,
    pub value: String,
    pub account_id: Option<i64>,
    pub target: String,
}

pub fn filters(db: &Connection) -> rusqlite::Result<Vec<Filter>> {
    db.prepare("SELECT id, field, value, account_id, target FROM filters ORDER BY id")?
        .query_map([], |r| Ok(Filter { id: r.get(0)?, field: r.get(1)?, value: r.get(2)?, account_id: r.get(3)?, target: r.get(4)? }))?
        .collect()
}

pub fn add_filter(db: &Connection, field: &str, value: &str, account_id: Option<i64>, target: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO filters(field, value, account_id, target) VALUES (?1, ?2, ?3, ?4)",
        params![field, value.trim(), account_id, target],
    )?;
    reclassify(db)
}

pub fn delete_filter(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM filters WHERE id = ?1", [id])?;
    reclassify(db)
}

impl Filter {
    fn matches(&self, from: &str, from_name: &str, subject: &str) -> bool {
        let v = self.value.to_lowercase();
        let hay = if self.field == "subject" { subject.to_lowercase() } else { format!("{from} {from_name}").to_lowercase() };
        !v.is_empty() && hay.contains(&v)
    }
}

/// Inbox mail that a filter sends to a folder: (folder, uids), for one account.
pub fn filter_moves(db: &Connection, account_id: i64) -> rusqlite::Result<Vec<(String, Vec<u32>)>> {
    let fs: Vec<Filter> = filters(db)?.into_iter().filter(|f| f.account_id == Some(account_id) && f.target.starts_with("folder:")).collect();
    if fs.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<(u32, String, String, String)> = db
        .prepare("SELECT uid, from_addr, from_name, subject FROM messages WHERE account_id = ?1 AND kind = 'inbox'")?
        .query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let mut out: Vec<(String, Vec<u32>)> = Vec::new();
    for (uid, from, name, subject) in rows {
        if let Some(f) = fs.iter().find(|f| f.matches(&from, &name, &subject)) {
            let folder = f.target["folder:".len()..].to_string();
            match out.iter_mut().find(|(n, _)| *n == folder) {
                Some((_, uids)) => uids.push(uid),
                None => out.push((folder, vec![uid])),
            }
        }
    }
    Ok(out)
}

pub fn delete_uids(db: &Connection, account_id: i64, kind: &str, uids: &[u32]) -> rusqlite::Result<()> {
    for uid in uids {
        db.execute("DELETE FROM messages WHERE account_id = ?1 AND kind = ?2 AND uid = ?3", params![account_id, kind, uid])?;
    }
    Ok(())
}

pub fn remove_account(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM accounts WHERE id = ?1", [id]).map(|_| ())
}

/// Learn your display name from mail you sent with other apps, so your emails say "Adam <…>", not a bare address.
pub fn learn_name(db: &Connection, account_id: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE accounts SET name = (
           SELECT m.from_name FROM messages m WHERE m.account_id = accounts.id AND m.kind = 'sent'
             AND lower(m.from_addr) = lower(accounts.email) AND m.from_name != m.from_addr AND m.from_name != ''
           GROUP BY m.from_name ORDER BY count(*) DESC LIMIT 1)
         WHERE id = ?1 AND name IS NULL",
        [account_id],
    )?;
    Ok(())
}

// ---------- Sync bookkeeping ----------

/// If the server renumbered a folder (UIDVALIDITY changed), forget our copy of it.
pub fn check_uidvalidity(db: &Connection, p: &Place) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM messages WHERE account_id = ?1 AND kind = ?2 AND (uidvalidity != ?3 OR folder != ?4)",
        params![p.account_id, p.kind, p.uidvalidity, p.folder],
    )?;
    Ok(())
}

pub fn known_uids(db: &Connection, account_id: i64, kind: &str) -> rusqlite::Result<HashSet<u32>> {
    let mut st = db.prepare("SELECT uid FROM messages WHERE account_id = ?1 AND kind = ?2")?;
    let rows = st.query_map(params![account_id, kind], |r| r.get(0))?;
    rows.collect()
}

/// Drop local copies of mail that left the server folder (archived or deleted elsewhere).
pub fn keep_only(db: &Connection, account_id: i64, kind: &str, on_server: &HashSet<u32>) -> rusqlite::Result<()> {
    for uid in known_uids(db, account_id, kind)? {
        if !on_server.contains(&uid) {
            db.execute("DELETE FROM messages WHERE account_id = ?1 AND kind = ?2 AND uid = ?3", params![account_id, kind, uid])?;
        }
    }
    Ok(())
}

pub fn insert(db: &Connection, p: &Place, m: &NewMsg) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO messages(account_id, kind, folder, uidvalidity, uid, box, from_name, from_addr, to_addr, cc_addr,
           subject, preview, date, seen, html, text, body_loaded, has_list, precedence, auto_sub, msg_id, refs, reply_to, files, has_files, unsub, thread)
         VALUES (?1, ?2, ?3, ?4, ?5, 'needs', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
        params![p.account_id, p.kind, p.folder, p.uidvalidity, m.uid, m.from_name, m.from_addr.to_lowercase(), m.to_addr, m.cc_addr,
                m.subject, m.preview, m.date, m.seen, m.html, m.text, m.body_loaded, m.has_list, m.precedence, m.auto_sub,
                m.msg_id, m.refs, m.reply_to, m.files, m.has_files, m.unsub, thread_of(m.refs.as_deref(), m.msg_id.as_deref())],
    )?;
    Ok(())
}

/// A conversation is named after its first email: the first entry in References, else the email itself.
/// ponytail: mail with only In-Reply-To groups by its parent, not the very first email. Fine for most mail.
fn thread_of(refs: Option<&str>, msg_id: Option<&str>) -> Option<String> {
    refs.and_then(|r| r.split_whitespace().next()).or(msg_id).map(str::to_string)
}

pub fn set_seen_flags(db: &Connection, account_id: i64, kind: &str, seen: &HashSet<u32>) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    for uid in known_uids(db, account_id, kind)? {
        tx.execute(
            "UPDATE messages SET seen = ?4 WHERE account_id = ?1 AND kind = ?2 AND uid = ?3",
            params![account_id, kind, uid, seen.contains(&uid)],
        )?;
    }
    tx.commit()
}

/// Everyone you've written to (from your Sent folder) counts as a real person.
pub fn contacts_from_sent(db: &Connection) -> rusqlite::Result<()> {
    let lists: Vec<String> = db
        .prepare("SELECT to_addr || ',' || cc_addr FROM messages WHERE kind = 'sent'")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let tx = db.unchecked_transaction()?;
    for a in lists.iter().flat_map(|l| l.split(',')).map(|a| a.trim().to_lowercase()).filter(|a| a.contains('@')) {
        tx.execute("INSERT OR IGNORE INTO contacts(addr) VALUES (?1)", [a])?;
    }
    tx.commit()
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Person {
    pub addr: String,
    pub name: String,
    pub saved: bool,
}

/// Everyone to suggest in To and Cc: saved contacts first, then whoever you email most.
/// The name is the one you saved, else the newest name they sent mail with.
pub fn people(db: &Connection) -> rusqlite::Result<Vec<Person>> {
    db.prepare(
        "SELECT c.addr,
                COALESCE(c.name, (SELECT from_name FROM messages WHERE from_addr = c.addr AND from_name != from_addr ORDER BY date DESC LIMIT 1), ''),
                c.saved
         FROM contacts c
         ORDER BY c.saved DESC,
                  (SELECT count(*) FROM messages WHERE from_addr = c.addr) + (SELECT count(*) FROM messages WHERE kind = 'sent' AND instr(to_addr, c.addr)) DESC,
                  c.addr",
    )?
    .query_map([], |r| Ok(Person { addr: r.get(0)?, name: r.get(1)?, saved: r.get(2)? }))?
    .collect()
}

/// Save someone (or rename them). They count as a real person, so their mail goes to Needs you.
pub fn save_contact(db: &Connection, addr: &str, name: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO contacts(addr, name, saved) VALUES (?1, ?2, 1) ON CONFLICT(addr) DO UPDATE SET name = excluded.name, saved = 1",
        params![addr.trim().to_lowercase(), Some(name).filter(|n| !n.is_empty())],
    )?;
    reclassify(db)
}

/// Forget a saved contact. If you've written to them, the next sync knows them again (without the name).
pub fn remove_contact(db: &Connection, addr: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM contacts WHERE addr = ?1", [addr.to_lowercase()])?;
    reclassify(db)
}

pub fn is_saved_contact(db: &Connection, addr: &str) -> bool {
    db.query_row("SELECT saved FROM contacts WHERE addr = ?1", [addr.to_lowercase()], |r| r.get(0)).unwrap_or(false)
}

/// Addresses of saved contacts whose name matches every word typed (as the start of a word), for search.
fn contacts_named(db: &Connection, query: &str) -> rusqlite::Result<Vec<String>> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let saved: Vec<(String, String)> = db
        .prepare("SELECT addr, name FROM contacts WHERE saved = 1 AND name IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(saved
        .into_iter()
        .filter(|(_, name)| {
            let name = name.to_lowercase();
            !words.is_empty() && words.iter().all(|w| name.split_whitespace().any(|n| n.starts_with(w.as_str())))
        })
        .map(|(addr, _)| addr)
        .collect())
}

/// Re-run the Important/Other rules on every inbox message. Cheap: a few thousand rows.
pub fn reclassify(db: &Connection) -> rusqlite::Result<()> {
    let contacts: HashSet<String> = db.prepare("SELECT addr FROM contacts")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let rules: Vec<(String, String)> = db.prepare("SELECT addr, box FROM sender_rules")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let rule_for = |addr: &str| rules.iter().find(|(a, _)| a == addr).map(|(_, b)| b.clone());
    // Your sender choices win; then filters that send mail to Needs you / Other; then the automatic rules.
    let box_filters: Vec<Filter> = filters(db)?.into_iter().filter(|f| f.target == "needs" || f.target == "other").collect();

    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, String, bool, Option<String>, Option<String>, String, String, String)> = db
        .prepare("SELECT id, from_addr, has_list, precedence, auto_sub, box, from_name, subject FROM messages WHERE kind = 'inbox'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
        .collect::<Result<_, _>>()?;

    let tx = db.unchecked_transaction()?;
    for (id, from, has_list, prec, auto, old, name, subject) in rows {
        let choice = rule_for(&from).or_else(|| box_filters.iter().find(|f| f.matches(&from, &name, &subject)).map(|f| f.target.clone()));
        let s = Signals {
            from: &from,
            has_list_header: has_list,
            precedence: prec.as_deref(),
            auto_submitted: auto.as_deref(),
            known_contact: contacts.contains(&from),
        };
        let b = classify(&s, choice.as_deref());
        if b != old {
            tx.execute("UPDATE messages SET box = ?2 WHERE id = ?1", params![id, b])?;
        }
    }
    tx.commit()
}

pub fn set_sender_rule(db: &Connection, addr: &str, box_: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO sender_rules(addr, box) VALUES (?1, ?2)", params![addr.to_lowercase(), box_])?;
    reclassify(db)
}

/// The senders you sorted by hand, for Settings.
pub fn sender_rules(db: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    db.prepare("SELECT addr, box FROM sender_rules ORDER BY addr")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

/// Forget a choice: that sender's mail is sorted automatically again.
pub fn forget_sender_rule(db: &Connection, addr: &str) -> rusqlite::Result<()> {
    db.execute("DELETE FROM sender_rules WHERE addr = ?1", params![addr.to_lowercase()])?;
    reclassify(db)
}

// ---------- Reading ----------

/// Turn what the user typed into a safe FTS5 query: every word must match as a prefix.
fn fts_query(q: &str) -> String {
    q.split_whitespace()
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `view` is "needs", "other" or "sent". A search looks everywhere.
pub fn list(db: &Connection, view: &str, account_id: Option<i64>, query: &str) -> rusqlite::Result<Vec<Row>> {
    let q = fts_query(query);
    // One row per conversation (its newest email). Search and Snoozed list single emails.
    let by_thread = q.is_empty() && view != "snoozed";
    // Search: an email in the inbox and in a Gmail label is one email, listed once.
    let mut sql = String::from(
        "SELECT m.id, m.account_id, a.provider, m.kind, m.from_name, m.from_addr, m.to_addr, m.subject, m.preview, m.date,
                sum(m.seen = 0) = 0, m.box, sum(m.has_files) > 0, m.snooze_until, count(*),
                group_concat(CASE WHEN m.kind != 'sent' THEN m.id END),
                max(CASE WHEN m.date > abs(m.snooze_until) THEN m.date ELSE abs(m.snooze_until) END) AS k
         FROM messages m JOIN accounts a ON a.id = m.account_id WHERE 1=1",
    );
    // Searching a contact's saved name ("Mom") also finds mail from and to them.
    let named = serde_json::to_string(&if q.is_empty() { vec![] } else { contacts_named(db, query)? }).unwrap_or_default();
    if !q.is_empty() {
        sql += " AND ?1 IS NOT NULL AND (m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?3)
                  OR m.from_addr IN (SELECT value FROM json_each(?4))
                  OR EXISTS (SELECT 1 FROM json_each(?4) j WHERE instr(lower(m.to_addr), j.value)))";
    } else if view == "sent" {
        sql += " AND m.kind = 'sent' AND ?1 IS NOT NULL AND ?3 IS NOT NULL";
    } else if view.starts_with("folder:") {
        sql += " AND m.kind = ?1 AND ?3 IS NOT NULL"; // a folder you opened: kind is 'folder:<name>'
    } else if view == "snoozed" {
        // Snoozed inbox mail, and sent mail waiting for a reply.
        sql += " AND m.kind IN ('inbox', 'sent') AND m.snooze_until > unixepoch() AND ?1 IS NOT NULL AND ?3 IS NOT NULL";
    } else {
        // ?3 unused here; keeps the parameter count fixed. Sent mail nobody answered comes back to Needs you.
        sql += " AND ((m.kind = 'inbox' AND m.box = ?1 AND m.snooze_until <= unixepoch())
                   OR (?1 = 'needs' AND m.kind = 'sent' AND m.snooze_until < 0)) AND ?3 IS NOT NULL";
    }
    // Snoozed mail comes back at the top, as if it just arrived. (The bare columns come from the row with max(k).)
    sql += &format!(
        " AND ?4 IS NOT NULL AND (?2 IS NULL OR m.account_id = ?2) GROUP BY {} ORDER BY k DESC LIMIT 500",
        if by_thread { "COALESCE(m.thread, m.id)" } else if !q.is_empty() { "COALESCE(m.msg_id, m.id)" } else { "m.id" }
    );
    let mut st = db.prepare(&sql)?;
    let rows = st.query_map(params![view, account_id, q, named], row)?;
    rows.collect()
}

/// The other emails of a conversation (yours included), oldest first. Each email once: Gmail keeps copies per label.
pub fn conversation(db: &Connection, id: i64) -> rusqlite::Result<Vec<Row>> {
    db.prepare(
        "SELECT m.id, m.account_id, a.provider, m.kind, m.from_name, m.from_addr, m.to_addr, m.subject, m.preview, m.date,
                m.seen, m.box, m.has_files, m.snooze_until, 1, NULL
         FROM messages m JOIN accounts a ON a.id = m.account_id, messages me
         WHERE me.id = ?1 AND m.thread = me.thread AND m.id != me.id AND COALESCE(m.msg_id, '') != COALESCE(me.msg_id, '-')
         GROUP BY COALESCE(m.msg_id, m.id) ORDER BY m.date",
    )?
    .query_map([id], row)?
    .collect()
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Counts {
    pub needs: i64,
    pub other: i64,
    pub sent: i64,
    pub drafts: i64,
    pub snoozed: i64,
}

pub fn counts(db: &Connection) -> rusqlite::Result<Counts> {
    db.query_row(
        // Inbox counts are conversations, like the list.
        "SELECT (SELECT count(DISTINCT COALESCE(thread, id)) FROM messages WHERE (kind = 'inbox' AND box = 'needs' AND snooze_until <= unixepoch())
                                                                        OR (kind = 'sent' AND snooze_until < 0)),
                (SELECT count(DISTINCT COALESCE(thread, id)) FROM messages WHERE kind = 'inbox' AND box = 'other' AND snooze_until <= unixepoch()),
                (SELECT count(*) FROM messages WHERE kind = 'sent'), (SELECT count(*) FROM drafts),
                (SELECT count(*) FROM messages WHERE kind IN ('inbox', 'sent') AND snooze_until > unixepoch())",
        [],
        |r| Ok(Counts { needs: r.get(0)?, other: r.get(1)?, sent: r.get(2)?, drafts: r.get(3)?, snoozed: r.get(4)? }),
    )
}

pub struct Full {
    pub kind: String,
    pub account_id: i64,
    pub folder: String,
    pub uid: u32,
    pub from_name: String,
    pub from_addr: String,
    pub to_addr: String,
    pub cc_addr: String,
    pub subject: String,
    pub date: i64,
    pub html: Option<String>,
    pub text: String,
    pub body_loaded: bool,
    pub msg_id: Option<String>,
    pub refs: Option<String>,
    pub reply_to: Option<String>,
    pub files: String,
    pub unsub: Option<String>,
    pub has_list: bool,
    pub seen: bool,
}

pub fn get(db: &Connection, id: i64) -> rusqlite::Result<Option<Full>> {
    db.query_row(
        "SELECT kind, account_id, folder, uid, from_name, from_addr, to_addr, cc_addr, subject, date, html, text, body_loaded, msg_id, refs, reply_to, files,
                unsub, has_list, seen
         FROM messages WHERE id = ?1",
        [id],
        |r| Ok(Full {
            kind: r.get(0)?, account_id: r.get(1)?, folder: r.get(2)?, uid: r.get(3)?, from_name: r.get(4)?, from_addr: r.get(5)?,
            to_addr: r.get(6)?, cc_addr: r.get(7)?, subject: r.get(8)?, date: r.get(9)?, html: r.get(10)?, text: r.get(11)?,
            body_loaded: r.get(12)?, msg_id: r.get(13)?, refs: r.get(14)?, reply_to: r.get(15)?, files: r.get(16)?,
            unsub: r.get(17)?, has_list: r.get(18)?, seen: r.get(19)?,
        }),
    )
    .optional()
}

pub fn set_body(db: &Connection, id: i64, html: Option<&str>, text: &str, files: &str, unsub: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE messages SET html = ?2, text = ?3, files = ?4, has_files = ?4 != '[]', body_loaded = 1, unsub = ?5 WHERE id = ?1",
        params![id, html, text, files, unsub],
    )
    .map(|_| ())
}

pub fn mark_seen(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE messages SET seen = 1 WHERE id = ?1", [id]).map(|_| ())
}

/// Hide an email until `until` (unix time). 0 brings it back now.
pub fn snooze(db: &Connection, id: i64, until: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE messages SET snooze_until = ?2 WHERE id = ?1", params![id, until]).map(|_| ())
}

/// Snoozes that just ran out: (sender, subject). Clears them so each one is reported once.
pub fn wake_snoozed(db: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let woke = db
        .prepare(
            "SELECT CASE WHEN kind = 'sent' THEN 'No reply from ' || to_addr ELSE from_name END, subject
             FROM messages WHERE snooze_until > 0 AND snooze_until <= unixepoch()",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    // Negative = "came back at that time": still sorts to the top, never reported twice.
    db.execute("UPDATE messages SET snooze_until = -snooze_until WHERE snooze_until > 0 AND snooze_until <= unixepoch()", [])?;
    Ok(woke)
}

/// Remind me at `due` (unix time) if nobody answers the email with this Message-ID.
pub fn add_followup(db: &Connection, msg_id: &str, due: i64) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO followups(msg_id, due) VALUES (?1, ?2)", params![msg_id, due]).map(|_| ())
}

/// After a sync: a reply clears the reminder; otherwise it moves onto the synced sent copy as a snooze,
/// so wake_snoozed brings it back to Needs you when it's due.
pub fn apply_followups(db: &Connection) -> rusqlite::Result<()> {
    let replied = "SELECT 1 FROM messages r WHERE r.kind != 'sent' AND instr(r.refs, {id}) > 0";
    db.execute_batch(&format!(
        "DELETE FROM followups WHERE EXISTS ({});
         UPDATE messages SET snooze_until = 0 WHERE kind = 'sent' AND snooze_until != 0 AND msg_id IS NOT NULL AND EXISTS ({});
         UPDATE messages SET snooze_until = (SELECT due FROM followups f WHERE f.msg_id = messages.msg_id)
           WHERE kind = 'sent' AND msg_id IN (SELECT msg_id FROM followups);
         DELETE FROM followups WHERE msg_id IN (SELECT msg_id FROM messages WHERE kind = 'sent' AND msg_id IS NOT NULL);",
        replied.replace("{id}", "followups.msg_id"),
        replied.replace("{id}", "messages.msg_id"),
    ))
}

pub fn newest_id(db: &Connection) -> i64 {
    db.query_row("SELECT COALESCE(max(id), 0) FROM messages", [], |r| r.get(0)).unwrap_or(0)
}

/// New unread "Needs you" mail since `after_id` that arrived recently (so a first download stays quiet).
pub fn fresh_needs(db: &Connection, after_id: i64) -> rusqlite::Result<Vec<(String, String)>> {
    db.prepare(
        "SELECT from_name, subject FROM messages WHERE id > ?1 AND kind = 'inbox' AND box = 'needs' AND seen = 0
           AND snooze_until = 0 AND date > unixepoch() - 7200 ORDER BY date DESC",
    )?
    .query_map([after_id], |r| Ok((r.get(0)?, r.get(1)?)))?
    .collect()
}

pub fn delete(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM messages WHERE id = ?1", [id]).map(|_| ())
}

// ---------- Drafts (kept on this Mac) ----------

#[derive(Serialize, Debug)]
pub struct Draft {
    pub id: i64,
    pub account_id: i64,
    pub to_addr: String,
    pub cc_addr: String,
    pub subject: String,
    pub body: String,
    pub reply_to_id: Option<i64>,
    pub updated: i64,
    pub has_files: bool,
    pub send_at: Option<i64>,
    pub remind_at: Option<i64>,
}

/// `files` is None when the attachments didn't change, so typing never rewrites big files.
pub fn save_draft(db: &Connection, d: &Draft, files: Option<&str>) -> rusqlite::Result<i64> {
    let changed = db.execute(
        "UPDATE drafts SET account_id = ?2, to_addr = ?3, cc_addr = ?4, subject = ?5, body = ?6, reply_to_id = ?7, updated = ?8,
           files = COALESCE(?9, files) WHERE id = ?1",
        params![d.id, d.account_id, d.to_addr, d.cc_addr, d.subject, d.body, d.reply_to_id, d.updated, files],
    )?;
    if changed == 1 {
        return Ok(d.id);
    }
    db.execute(
        "INSERT INTO drafts(account_id, to_addr, cc_addr, subject, body, reply_to_id, updated, files) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, COALESCE(?8, '[]'))",
        params![d.account_id, d.to_addr, d.cc_addr, d.subject, d.body, d.reply_to_id, d.updated, files],
    )?;
    Ok(db.last_insert_rowid())
}

pub fn draft_files(db: &Connection, id: i64) -> rusqlite::Result<String> {
    db.query_row("SELECT files FROM drafts WHERE id = ?1", [id], |r| r.get(0))
}

pub fn drafts(db: &Connection, account_id: Option<i64>) -> rusqlite::Result<Vec<Draft>> {
    let mut st = db.prepare(
        "SELECT id, account_id, to_addr, cc_addr, subject, body, reply_to_id, updated, files != '[]', send_at, remind_at FROM drafts
         WHERE ?1 IS NULL OR account_id = ?1 ORDER BY send_at IS NULL, send_at, updated DESC",
    )?;
    let rows = st.query_map([account_id], draft_row)?;
    rows.collect()
}

fn draft_row(r: &rusqlite::Row) -> rusqlite::Result<Draft> {
    Ok(Draft {
        id: r.get(0)?, account_id: r.get(1)?, to_addr: r.get(2)?, cc_addr: r.get(3)?, subject: r.get(4)?, body: r.get(5)?,
        reply_to_id: r.get(6)?, updated: r.get(7)?, has_files: r.get(8)?, send_at: r.get(9)?, remind_at: r.get(10)?,
    })
}

/// Send later: set (or clear, with None) when a draft goes out.
pub fn schedule_draft(db: &Connection, id: i64, send_at: Option<i64>, remind_at: Option<i64>) -> rusqlite::Result<()> {
    db.execute("UPDATE drafts SET send_at = ?2, remind_at = ?3 WHERE id = ?1", params![id, send_at, remind_at]).map(|_| ())
}

/// Scheduled drafts whose time has come, with their files.
pub fn due_drafts(db: &Connection, now: i64) -> rusqlite::Result<Vec<(Draft, String)>> {
    let mut st = db.prepare(
        "SELECT id, account_id, to_addr, cc_addr, subject, body, reply_to_id, updated, files != '[]', send_at, remind_at, files
         FROM drafts WHERE send_at <= ?1 ORDER BY send_at",
    )?;
    let rows = st.query_map([now], |r| Ok((draft_row(r)?, r.get(11)?)))?;
    rows.collect()
}

pub fn setting(db: &Connection, key: &str) -> String {
    db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).unwrap_or_default()
}

pub fn set_setting(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", [key, value]).map(|_| ())
}

pub fn delete_draft(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM drafts WHERE id = ?1", [id]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(uid: u32, from: &str, subject: &str, has_list: bool) -> NewMsg {
        NewMsg {
            uid, from_name: "Someone".into(), from_addr: from.into(), to_addr: "me@x.com".into(), cc_addr: String::new(),
            subject: subject.into(), preview: "hello there".into(), date: uid as i64, seen: false, html: None,
            text: format!("body of {subject}"), body_loaded: true, has_list, precedence: None, auto_sub: None,
            msg_id: None, refs: None, reply_to: None, files: "[]".into(), has_files: false, unsub: String::new(),
        }
    }

    #[test]
    fn inbox_sent_search_rules_drafts() {
        let db = open(":memory:").unwrap();
        let a = add_account(&db, "me@icloud.com", "icloud", "imap.mail.me.com", 993).unwrap();
        let inbox = Place { account_id: a, kind: "inbox", folder: "INBOX", uidvalidity: 1 };
        let sent = Place { account_id: a, kind: "sent", folder: "Sent Messages", uidvalidity: 7 };
        insert(&db, &inbox, &msg(1, "anna@example.com", "Saturday lunch", false)).unwrap();
        insert(&db, &inbox, &msg(2, "news@shop.com", "Winter sale", true)).unwrap();
        insert(&db, &inbox, &msg(3, "boss@work.com", "Quarterly plan", true)).unwrap();
        // Same uid in another folder is a different email.
        let mut mine = msg(1, "me@icloud.com", "Plan reply", false);
        mine.from_name = "Adam M".into();
        mine.to_addr = "Boss@Work.com".into();
        mine.cc_addr = "cc@x.com".into();
        insert(&db, &sent, &mine).unwrap();

        contacts_from_sent(&db).unwrap();
        reclassify(&db).unwrap();
        learn_name(&db, a).unwrap();
        assert_eq!(account(&db, a).unwrap().name.as_deref(), Some("Adam M"), "name learned from Sent");

        let needs = list(&db, "needs", None, "").unwrap();
        assert_eq!(needs.iter().map(|r| r.id).collect::<Vec<_>>(), vec![3, 1], "newest first, contact rescued from Other");
        assert_eq!(list(&db, "other", None, "").unwrap().len(), 1);
        assert_eq!(list(&db, "sent", None, "").unwrap()[0].subject, "Plan reply");
        assert_eq!(counts(&db).unwrap(), Counts { needs: 2, other: 1, sent: 1, drafts: 0, snoozed: 0 });

        // Search crosses Needs you, Other and Sent; prefix match; quotes are harmless.
        assert_eq!(list(&db, "needs", None, "win").unwrap()[0].subject, "Winter sale");
        assert_eq!(list(&db, "needs", None, "\"plan").unwrap().len(), 2);
        assert!(list(&db, "needs", Some(999), "lunch").unwrap().is_empty());

        // Your choice sticks.
        set_sender_rule(&db, "news@shop.com", "needs").unwrap();
        assert_eq!(counts(&db).unwrap().needs, 3);
        assert_eq!(sender_rules(&db).unwrap(), vec![("news@shop.com".into(), "needs".into())]);
        forget_sender_rule(&db, "News@Shop.com").unwrap();
        assert_eq!(counts(&db).unwrap().needs, 2);
        set_sender_rule(&db, "news@shop.com", "needs").unwrap();

        // Mail archived elsewhere disappears locally, and from search. Sent untouched.
        keep_only(&db, a, "inbox", &HashSet::from([1, 3])).unwrap();
        assert!(list(&db, "needs", None, "winter").unwrap().is_empty());
        assert_eq!(counts(&db).unwrap().sent, 1);

        // Server renumbered the inbox: inbox starts fresh, Sent stays.
        check_uidvalidity(&db, &Place { uidvalidity: 42, ..inbox }).unwrap();
        assert_eq!(counts(&db).unwrap(), Counts { needs: 0, other: 0, sent: 1, drafts: 0, snoozed: 0 });

        // Drafts: save, update in place, list, delete.
        let mut d = Draft { id: 0, account_id: a, to_addr: "x@y.com".into(), cc_addr: "".into(), subject: "Hi".into(), body: "one".into(), reply_to_id: None, updated: 1, has_files: false, send_at: None, remind_at: None };
        d.id = save_draft(&db, &d, Some(r#"[{"name":"a.pdf"}]"#)).unwrap();
        d.body = "two".into();
        assert_eq!(save_draft(&db, &d, None).unwrap(), d.id);
        let all = drafts(&db, None).unwrap();
        assert_eq!((all.len(), all[0].body.as_str(), all[0].has_files), (1, "two", true), "typing keeps the attachments");
        assert!(draft_files(&db, d.id).unwrap().contains("a.pdf"));
        // Send later: only drafts whose time has come are due.
        schedule_draft(&db, d.id, Some(100), Some(500)).unwrap();
        assert!(due_drafts(&db, 99).unwrap().is_empty());
        let due = due_drafts(&db, 100).unwrap();
        assert_eq!((due[0].0.send_at, due[0].0.remind_at), (Some(100), Some(500)));
        assert!(due[0].1.contains("a.pdf"));
        schedule_draft(&db, d.id, None, None).unwrap();
        assert!(due_drafts(&db, 1000).unwrap().is_empty());
        delete_draft(&db, d.id).unwrap();
        assert!(drafts(&db, Some(a)).unwrap().is_empty());
        set_setting(&db, "ai_model", "llama3").unwrap();
        set_setting(&db, "ai_model", "qwen3").unwrap();
        assert_eq!((setting(&db, "ai_model"), setting(&db, "nope")), ("qwen3".into(), String::new()));
    }

    #[test]
    fn old_database_is_upgraded_and_keeps_accounts() {
        let path = std::env::temp_dir().join(format!("newmail-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let old = Connection::open(&path).unwrap();
            old.execute_batch(
                "CREATE TABLE accounts (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, provider TEXT NOT NULL, host TEXT NOT NULL, port INTEGER NOT NULL, uidvalidity INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO accounts(email, provider, host, port) VALUES ('me@gmail.com', 'gmail', 'imap.gmail.com', 993);
                 CREATE TABLE messages (id INTEGER PRIMARY KEY, uid INTEGER);",
            )
            .unwrap();
        }
        let db = open(path.to_str().unwrap()).unwrap();
        let accts = accounts(&db).unwrap();
        assert_eq!((accts.len(), accts[0].name.clone()), (1, None));
        assert_eq!(counts(&db).unwrap().sent, 0);
        drop(db);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn snooze_hides_then_brings_mail_back_once() {
        let db = open(":memory:").unwrap();
        let a = add_account(&db, "me@icloud.com", "icloud", "h", 993).unwrap();
        let inbox = Place { account_id: a, kind: "inbox", folder: "INBOX", uidvalidity: 1 };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let mut fresh = msg(1, "anna@example.com", "Lunch?", false);
        fresh.date = now - 100;
        insert(&db, &inbox, &fresh).unwrap();
        insert(&db, &inbox, &msg(2, "bob@example.com", "Old news", false)).unwrap(); // date = 2: long ago
        assert_eq!(fresh_needs(&db, 0).unwrap(), vec![("Someone".into(), "Lunch?".into())], "only recent mail notifies");
        assert!(fresh_needs(&db, newest_id(&db)).unwrap().is_empty());

        snooze(&db, 1, now + 3600).unwrap();
        assert_eq!(list(&db, "needs", None, "").unwrap().len(), 1);
        assert_eq!(list(&db, "snoozed", None, "").unwrap()[0].id, 1);
        assert_eq!(counts(&db).unwrap().snoozed, 1);
        assert!(wake_snoozed(&db).unwrap().is_empty(), "not time yet");

        snooze(&db, 2, now - 1).unwrap(); // a snooze that just ran out
        assert_eq!(wake_snoozed(&db).unwrap(), vec![("Someone".into(), "Old news".into())]);
        assert!(wake_snoozed(&db).unwrap().is_empty(), "reported once");
        snooze(&db, 1, 0).unwrap();
        assert_eq!(list(&db, "needs", None, "").unwrap()[0].id, 2, "woken mail sits on top");
    }

    #[test]
    fn filters_sort_and_move_and_inboxes_get_names() {
        let db = open(":memory:").unwrap();
        let a = add_account(&db, "me@gmail.com", "gmail", "h", 993).unwrap();
        let inbox = Place { account_id: a, kind: "inbox", folder: "INBOX", uidvalidity: 1 };
        insert(&db, &inbox, &msg(1, "orders@amazon.com", "Your order shipped", false)).unwrap();
        insert(&db, &inbox, &msg(2, "anna@example.com", "Invoice for March", false)).unwrap();
        insert(&db, &inbox, &msg(3, "anna@example.com", "Lunch?", false)).unwrap();
        reclassify(&db).unwrap();

        add_filter(&db, "subject", "INVOICE", None, "other").unwrap();
        assert_eq!(list(&db, "other", None, "").unwrap()[0].id, 2, "subject filter, any case");
        set_sender_rule(&db, "anna@example.com", "needs").unwrap();
        assert_eq!(counts(&db).unwrap().other, 0, "your sender choice wins over a filter");

        add_filter(&db, "from", "Amazon", Some(a), "folder:Shopping").unwrap();
        assert_eq!(filter_moves(&db, a).unwrap(), vec![("Shopping".to_string(), vec![1])]);
        delete_uids(&db, a, "inbox", &[1]).unwrap();
        assert!(filter_moves(&db, a).unwrap().is_empty());
        let id = filters(&db).unwrap()[1].id;
        delete_filter(&db, id).unwrap();
        assert_eq!(filters(&db).unwrap().len(), 1);

        set_folders(&db, a, &["Shopping".into(), "Work".into()]).unwrap();
        add_folder(&db, a, "Trips").unwrap();
        assert_eq!(folders(&db).unwrap().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Shopping", "Trips", "Work"]);

        rename_account(&db, a, "  Personal ").unwrap();
        assert_eq!(account(&db, a).unwrap().label.as_deref(), Some("Personal"));
        rename_account(&db, a, "").unwrap();
        assert_eq!(account(&db, a).unwrap().label, None);
    }

    #[test]
    fn conversations_group_and_unanswered_mail_comes_back() {
        let db = open(":memory:").unwrap();
        let a = add_account(&db, "me@icloud.com", "icloud", "imap.mail.me.com", 993).unwrap();
        let inbox = Place { account_id: a, kind: "inbox", folder: "INBOX", uidvalidity: 1 };
        let sent = Place { account_id: a, kind: "sent", folder: "Sent", uidvalidity: 1 };
        db.execute("INSERT INTO contacts(addr) VALUES ('anna@x.com')", []).unwrap();
        let mut first = msg(1, "anna@x.com", "Lunch?", false);
        first.msg_id = Some("<a@x>".into());
        let mut mine = msg(2, "me@icloud.com", "Re: Lunch?", false);
        (mine.msg_id, mine.refs, mine.to_addr) = (Some("<b@x>".into()), Some("<a@x>".into()), "anna@x.com".into());
        let mut again = msg(3, "anna@x.com", "Re: Lunch?", false);
        (again.msg_id, again.refs, again.seen) = (Some("<c@x>".into()), Some("<a@x> <b@x>".into()), true);
        insert(&db, &inbox, &first).unwrap();
        insert(&db, &sent, &mine).unwrap();
        insert(&db, &inbox, &again).unwrap();
        insert(&db, &inbox, &msg(4, "bob@x.com", "Other topic", false)).unwrap();
        reclassify(&db).unwrap();

        let needs = list(&db, "needs", None, "").unwrap();
        assert_eq!(needs.len(), 2, "Anna's two emails are one conversation");
        let lunch = needs.iter().find(|r| r.count == 2).unwrap();
        assert_eq!(lunch.subject, "Re: Lunch?", "the newest email stands for it");
        assert!(!lunch.seen, "unread while any email in it is unread");
        assert_eq!(lunch.ids.len(), 2);
        let rest = conversation(&db, lunch.id).unwrap();
        assert_eq!(rest.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(), vec!["Lunch?", "Re: Lunch?"], "your reply is in it, oldest first");
        let found = list(&db, "", None, "lunch").unwrap();
        assert_eq!(found.len(), 3, "search lists single emails: {:?}", found.iter().map(|r| (&r.subject, &r.kind)).collect::<Vec<_>>());

        // Remind me: no reply yet, so it rides on the sent copy and comes back when due.
        let mut ask = msg(5, "me@icloud.com", "Invoice?", false);
        (ask.msg_id, ask.to_addr) = (Some("<d@x>".into()), "carl@x.com".into());
        add_followup(&db, "<d@x>", 100).unwrap(); // already due
        add_followup(&db, "<b@x>", 100).unwrap(); // Anna already answered this one
        apply_followups(&db).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM followups", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "answered: dropped; not synced yet: kept");
        insert(&db, &sent, &ask).unwrap();
        apply_followups(&db).unwrap();
        assert_eq!(wake_snoozed(&db).unwrap(), vec![("No reply from carl@x.com".to_string(), "Invoice?".to_string())]);
        let needs = list(&db, "needs", None, "").unwrap();
        assert_eq!(needs[0].subject, "Invoice?", "unanswered mail comes back on top of Needs you");
        assert_eq!(counts(&db).unwrap().needs, 3);
        let mut reply = msg(6, "carl@x.com", "Re: Invoice?", false);
        reply.refs = Some("<d@x>".into());
        insert(&db, &inbox, &reply).unwrap();
        apply_followups(&db).unwrap();
        assert!(list(&db, "needs", None, "").unwrap().iter().all(|r| r.kind != "sent"), "the reply clears the reminder");
    }

    #[test]
    fn saved_contacts_are_suggested_and_searchable_by_name() {
        let db = open(":memory:").unwrap();
        let a = add_account(&db, "me@icloud.com", "icloud", "imap.mail.me.com", 993).unwrap();
        let inbox = Place { account_id: a, kind: "inbox", folder: "INBOX", uidvalidity: 1 };
        let sent = Place { account_id: a, kind: "sent", folder: "Sent", uidvalidity: 1 };
        let mut anna = msg(1, "anna@x.com", "Hello", true); // looks like a newsletter: Other
        anna.from_name = "Anna Kowalska".into();
        insert(&db, &inbox, &anna).unwrap();
        let mut mine = msg(2, "me@icloud.com", "Plans", false);
        mine.to_addr = "bob@x.com".into();
        insert(&db, &sent, &mine).unwrap();
        contacts_from_sent(&db).unwrap();
        reclassify(&db).unwrap();
        assert_eq!(list(&db, "other", None, "").unwrap().len(), 1);

        save_contact(&db, "Anna@x.com", "Mama").unwrap();
        assert!(is_saved_contact(&db, "anna@x.com"));
        assert_eq!(list(&db, "needs", None, "").unwrap().len(), 1, "a saved contact's mail needs you");
        assert_eq!(people(&db).unwrap(), vec![
            Person { addr: "anna@x.com".into(), name: "Mama".into(), saved: true },
            Person { addr: "bob@x.com".into(), name: "".into(), saved: false },
        ]);
        assert_eq!(list(&db, "", None, "mam").unwrap().len(), 1, "her saved name finds her mail");
        save_contact(&db, "bob@x.com", "Bob Builder").unwrap();
        assert_eq!(list(&db, "", None, "bob bui").unwrap()[0].subject, "Plans", "and mail you sent them");

        remove_contact(&db, "anna@x.com").unwrap();
        assert!(!is_saved_contact(&db, "anna@x.com"));
        assert_eq!(people(&db).unwrap()[0].name, "Bob Builder");
    }
}
