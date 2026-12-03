//! Talks IMAP straight to the mail provider. No Inlet server in between.

use crate::store::{self, Account, NewMsg};
use imap::types::NameAttribute;
use mail_parser::{Address, Message, MessageParser, MessagePart, MimeHeaders};
use native_tls::{TlsConnector, TlsStream};
use rusqlite::Connection;
use std::collections::HashSet;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

type Session = imap::Session<TlsStream<TcpStream>>;

/// How many recent inbox emails we keep on the Mac per account.
const WINDOW: usize = 300;
/// Bigger emails (usually attachments) only get their headers until you open them.
const MAX_AUTO_BODY: u32 = 1_500_000;

pub struct Provider {
    pub host: &'static str,
    pub port: u16,
}

pub fn provider(name: &str) -> Option<Provider> {
    match name {
        "icloud" => Some(Provider { host: "imap.mail.me.com", port: 993 }),
        "gmail" => Some(Provider { host: "imap.gmail.com", port: 993 }),
        "outlook" => Some(Provider { host: "outlook.office365.com", port: 993 }),
        _ => None,
    }
}

/// How we prove it's you: an app password (iCloud, Gmail, others) or a Microsoft sign-in token (Outlook).
pub enum Auth {
    Password(String),
    Token(String),
}

/// IMAP's XOAUTH2 login message.
struct XOAuth2<'a> {
    user: &'a str,
    token: &'a str,
}
impl imap::Authenticator for XOAuth2<'_> {
    type Response = String;
    fn process(&self, _: &[u8]) -> String {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

fn friendly(e: imap::Error) -> String {
    let s = e.to_string();
    let l = s.to_lowercase();
    if l.contains("auth") || l.contains("login") || l.contains("credentials") || l.contains("password") {
        "The email or password was not accepted. Check both and try again.".into()
    } else {
        format!("Mail server error: {s}")
    }
}

pub fn connect(host: &str, port: u16, user: &str, auth: &Auth) -> Result<Session, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|_| format!("Can't find {host}. Are you online?"))?
        .next()
        .ok_or(format!("Can't find {host}."))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15)).map_err(|_| format!("Can't reach {host}. Are you online?"))?;
    tcp.set_read_timeout(Some(Duration::from_secs(60))).ok();
    tcp.set_write_timeout(Some(Duration::from_secs(60))).ok();
    let tls = TlsConnector::builder().build().map_err(|e| e.to_string())?;
    let stream = tls.connect(host, tcp).map_err(|e| format!("Secure connection to {host} failed: {e}"))?;
    let mut client = imap::Client::new(stream);
    client.read_greeting().map_err(friendly)?;
    let pass = match auth {
        Auth::Token(token) => {
            return client.authenticate("XOAUTH2", &XOAuth2 { user, token }).map_err(|(e, _)| {
                format!("Microsoft signed you in, but the mailbox refused it. Is IMAP turned on in Outlook settings? ({e})")
            })
        }
        Auth::Password(p) => p,
    };
    match client.login(user, pass) {
        Ok(s) => Ok(s),
        // iCloud sometimes wants only the part before @ as the username.
        Err((_, client)) if host == "imap.mail.me.com" && user.contains('@') => {
            client.login(user.split('@').next().unwrap_or(user), pass).map_err(|(e, _)| friendly(e))
        }
        Err((e, _)) => Err(friendly(e)),
    }
}

/// Instant mail: wait on the inbox with IMAP IDLE until the server says something changed.
/// Ok(true) = changed, Ok(false) = timed out. A fresh connection each round, so a dead network never hangs it.
/// Servers without IDLE just wait out the timeout; the regular check still finds their mail.
pub fn wait_for_mail(a: &Account, auth: &Auth, timeout: Duration) -> Result<bool, String> {
    let mut s = connect(&a.host, a.port, &a.email, auth)?;
    s.select("INBOX").map_err(friendly)?;
    if !s.capabilities().map(|c| c.has_str("IDLE")).unwrap_or(false) {
        s.logout().ok();
        std::thread::sleep(timeout);
        return Ok(false);
    }
    let outcome = s.idle().map_err(friendly)?.wait_with_timeout(timeout).map_err(friendly)?;
    s.logout().ok();
    Ok(outcome == imap::extensions::idle::WaitOutcome::MailboxChanged)
}

/// Find a folder by its special-use flag (\Sent, \Archive, \All), falling back to common names.
fn find_folder(s: &mut Session, flag: &str, names: &[&str]) -> Option<String> {
    let list = s.list(None, Some("*")).ok()?;
    let by_flag = list.iter().find(|n| {
        n.attributes().iter().any(|a| matches!(a, NameAttribute::Custom(c) if c.eq_ignore_ascii_case(flag)))
    });
    if let Some(n) = by_flag {
        return Some(n.name().to_string());
    }
    list.iter().find(|n| names.iter().any(|w| n.name().eq_ignore_ascii_case(w))).map(|n| n.name().to_string())
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",")
}

fn first_addr(a: Option<&Address>) -> (String, String) {
    let Some(first) = a.and_then(|a| a.first()) else { return (String::new(), String::new()) };
    let addr = first.address().unwrap_or("").to_string();
    let name = first.name().map(str::to_string).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| addr.clone());
    (name, addr)
}

fn all_addrs(a: Option<&Address>) -> Vec<String> {
    a.map(|a| a.iter().filter_map(|x| x.address().map(str::to_lowercase)).collect()).unwrap_or_default()
}

fn header<'a>(m: &'a Message, name: &'static str) -> Option<&'a str> {
    m.header_raw(name).map(str::trim)
}

pub fn preview(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(180).collect()
}

fn cid(p: &MessagePart) -> Option<String> {
    p.content_id().map(|c| c.trim().trim_start_matches('<').trim_end_matches('>').to_string()).filter(|c| !c.is_empty())
}

/// The email's HTML, only if it really has an HTML version (plain-text emails stay plain text).
/// Pictures placed inside the text ("cid:" links) are copied right into the HTML, so they show
/// without any network request: they came with the email, so they can't track you.
fn html_of(m: &Message) -> Option<String> {
    let mut html = m.html_part(0).filter(|p| p.is_text_html())?.text_contents()?.to_string();
    if html.contains("cid:") {
        use base64::Engine;
        for p in m.parts.iter().filter(|p| p.is_binary() && mime(p).starts_with("image/")) {
            if let Some(id) = cid(p) {
                let data = format!("data:{};base64,{}", mime(p), base64::engine::general_purpose::STANDARD.encode(p.contents()));
                html = html.replace(&format!("cid:{id}"), &data);
            }
        }
    }
    Some(html)
}

/// The files attached to an email, in a fixed order (the index is how we fetch one later).
/// Pictures shown inside the email text are not listed: they're part of the message, not files.
fn attachment_parts<'a>(m: &'a Message<'a>) -> Vec<&'a MessagePart<'a>> {
    let html = m.html_part(0).filter(|p| p.is_text_html()).and_then(|p| p.text_contents()).unwrap_or("");
    m.attachments()
        .filter(|p| {
            let shown_inside = cid(p).is_some_and(|id| html.contains(&format!("cid:{id}")));
            !shown_inside && !p.is_multipart()
        })
        .collect()
}

fn file_name(p: &MessagePart) -> String {
    let n = p.attachment_name().map(str::to_string).or_else(|| p.message().and_then(|m| m.subject()).map(|s| format!("{s}.eml")));
    // Never trust a name from an email as a path: keep only the last part, no hidden files.
    let n = n.unwrap_or_else(|| "attachment".into());
    let n = n.rsplit(['/', '\\']).next().unwrap_or("").trim().trim_start_matches('.').to_string();
    if n.is_empty() { "attachment".into() } else { n }
}

fn mime(p: &MessagePart) -> String {
    p.content_type()
        .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
        .unwrap_or_else(|| if p.is_message() { "message/rfc822".into() } else { "application/octet-stream".into() })
}

/// The attachment list we store: [{name, size, mime}] as JSON.
fn files_json(m: &Message) -> String {
    let list: Vec<_> = attachment_parts(m)
        .iter()
        .map(|p| serde_json::json!({ "name": file_name(p), "size": p.len(), "mime": mime(p) }))
        .collect();
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
}

/// How to unsubscribe, best way first: one click (RFC 8058), then an email, then a web page. '' when there's none.
fn unsub_of(m: &Message) -> String {
    let links: Vec<&str> = header(m, "List-Unsubscribe").unwrap_or("").split(',')
        .map(|l| l.trim().trim_start_matches('<').trim_end_matches('>').trim()).collect();
    let web = links.iter().find(|l| l.starts_with("https://"));
    let mail = links.iter().find(|l| l.starts_with("mailto:"));
    let one_click = header(m, "List-Unsubscribe-Post").is_some_and(|p| p.to_lowercase().contains("one-click"));
    match (web, mail) {
        (Some(u), _) if one_click => format!("post:{u}"),
        (_, Some(m)) => m.to_string(),
        (Some(u), _) => u.to_string(),
        _ => String::new(),
    }
}

/// References plus In-Reply-To (some apps only send that one), so replies find their conversation.
fn refs_of(m: &Message) -> Option<String> {
    let mut refs: Vec<&str> = header(m, "References").map(|r| r.split_whitespace().collect()).unwrap_or_default();
    if let Some(parent) = header(m, "In-Reply-To").and_then(|v| v.split_whitespace().next()) {
        if !refs.contains(&parent) {
            refs.push(parent);
        }
    }
    Some(refs.join(" ")).filter(|r| !r.is_empty())
}

/// Turn raw email bytes into what we store.
pub fn parse(uid: u32, raw: &[u8], body_loaded: bool, seen: bool, fallback_date: i64) -> Option<NewMsg> {
    let m = MessageParser::default().parse(raw)?;
    let (from_name, from_addr) = first_addr(m.from());
    let text = if body_loaded { m.body_text(0).map(|t| t.to_string()).unwrap_or_default() } else { String::new() };
    let html = if body_loaded { html_of(&m) } else { None };
    let files = if body_loaded { files_json(&m) } else { "[]".into() };
    // Big emails only have headers so far; "multipart/mixed" almost always means files.
    let has_files = if body_loaded { files != "[]" } else { m.content_type().is_some_and(|c| c.subtype().is_some_and(|s| s.eq_ignore_ascii_case("mixed"))) };
    Some(NewMsg {
        uid,
        from_name,
        from_addr,
        to_addr: all_addrs(m.to()).join(", "),
        cc_addr: all_addrs(m.cc()).join(", "),
        subject: m.subject().unwrap_or("(no subject)").to_string(),
        preview: preview(&text),
        date: m.date().map(|d| d.to_timestamp()).unwrap_or(fallback_date),
        seen,
        html,
        text,
        body_loaded,
        has_list: header(&m, "List-Unsubscribe").is_some() || header(&m, "List-Id").is_some(),
        precedence: header(&m, "Precedence").map(str::to_string),
        auto_sub: header(&m, "Auto-Submitted").map(str::to_string),
        msg_id: m.message_id().map(|id| format!("<{id}>")),
        refs: refs_of(&m),
        reply_to: Some(first_addr(m.reply_to()).1).filter(|a| !a.is_empty()),
        files,
        has_files,
        unsub: unsub_of(&m),
    })
}

/// Copy the newest `window` emails of one server folder into the local store.
fn sync_folder(s: &mut Session, db: &Mutex<Connection>, acct: &Account, kind: &str, folder: &str, window: usize) -> Result<usize, String> {
    let mbox = s.examine(folder).map_err(friendly)?; // read-only: syncing never changes your mail
    let place = store::Place { account_id: acct.id, kind, folder, uidvalidity: mbox.uid_validity.unwrap_or(0) };
    store::check_uidvalidity(&db.lock().unwrap(), &place).map_err(|e| e.to_string())?;

    let mut on_server: Vec<u32> = s.uid_search("ALL").map_err(friendly)?.into_iter().collect();
    on_server.sort_unstable();
    let wanted: Vec<u32> = on_server[on_server.len().saturating_sub(window)..].to_vec();
    let wanted_set: HashSet<u32> = wanted.iter().copied().collect();

    let known = {
        let d = db.lock().unwrap();
        store::keep_only(&d, acct.id, kind, &wanted_set).map_err(|e| e.to_string())?;
        store::known_uids(&d, acct.id, kind).map_err(|e| e.to_string())?
    };
    let new: Vec<u32> = wanted.iter().copied().filter(|u| !known.contains(u)).collect();

    let mut added = 0;
    for chunk in new.chunks(50) {
        // Pass 1: sizes and flags. Pass 2: full email for the small ones, headers for the big ones.
        let meta = s.uid_fetch(uid_set(chunk), "(UID FLAGS RFC822.SIZE INTERNALDATE)").map_err(friendly)?;
        let (mut small, mut big) = (Vec::new(), Vec::new());
        let mut info = std::collections::HashMap::new();
        for f in meta.iter() {
            let Some(uid) = f.uid else { continue };
            let seen = f.flags().iter().any(|fl| matches!(fl, imap::types::Flag::Seen));
            let date = f.internal_date().map(|d| d.timestamp()).unwrap_or(0);
            info.insert(uid, (seen, date));
            if f.size.unwrap_or(0) <= MAX_AUTO_BODY { small.push(uid) } else { big.push(uid) }
        }
        let mut parsed = Vec::new();
        if !small.is_empty() {
            for f in s.uid_fetch(uid_set(&small), "(UID BODY.PEEK[])").map_err(friendly)?.iter() {
                if let (Some(uid), Some(raw)) = (f.uid, f.body()) {
                    let (seen, date) = info.get(&uid).copied().unwrap_or((false, 0));
                    parsed.extend(parse(uid, raw, true, seen, date));
                }
            }
        }
        if !big.is_empty() {
            for f in s.uid_fetch(uid_set(&big), "(UID BODY.PEEK[HEADER])").map_err(friendly)?.iter() {
                if let (Some(uid), Some(raw)) = (f.uid, f.header()) {
                    let (seen, date) = info.get(&uid).copied().unwrap_or((false, 0));
                    parsed.extend(parse(uid, raw, false, seen, date));
                }
            }
        }
        let d = db.lock().unwrap();
        for m in &parsed {
            store::insert(&d, &place, m).map_err(|e| e.to_string())?;
        }
        added += parsed.len();
    }

    // Read/unread may have changed on your phone.
    let k: Vec<u32> = known.iter().copied().filter(|u| wanted_set.contains(u)).collect();
    if !k.is_empty() {
        let flags = s.uid_fetch(uid_set(&k), "(UID FLAGS)").map_err(friendly)?;
        let seen: HashSet<u32> = flags
            .iter()
            .filter(|f| f.flags().iter().any(|fl| matches!(fl, imap::types::Flag::Seen)))
            .filter_map(|f| f.uid)
            .collect();
        store::set_seen_flags(&db.lock().unwrap(), acct.id, kind, &seen).map_err(|e| e.to_string())?;
    }
    Ok(added)
}

fn sent_folder(s: &mut Session) -> Option<String> {
    find_folder(s, "\\Sent", &["Sent", "Sent Messages", "Sent Items", "[Gmail]/Sent Mail"])
}

/// Your own folders: everything except the inbox and the system ones (Sent, Trash, Spam, Drafts, All Mail…).
fn user_folders(s: &mut Session) -> Result<Vec<String>, String> {
    const SYSTEM_FLAGS: [&str; 9] = ["\\Sent", "\\Drafts", "\\Trash", "\\Junk", "\\All", "\\Archive", "\\Flagged", "\\Important", "\\NonExistent"];
    const SYSTEM_NAMES: [&str; 13] = ["inbox", "sent", "sent messages", "sent items", "drafts", "trash", "deleted messages", "deleted items",
        "junk", "spam", "archive", "outbox", "notes"];
    let list = s.list(None, Some("*")).map_err(friendly)?;
    let mut out: Vec<String> = list
        .iter()
        .filter(|n| {
            !n.attributes().iter().any(|a| match a {
                NameAttribute::NoSelect => true,
                NameAttribute::Custom(c) => SYSTEM_FLAGS.iter().any(|f| c.eq_ignore_ascii_case(f)),
                _ => false,
            })
        })
        .map(|n| n.name().to_string())
        .filter(|n| !n.starts_with("[Gmail]") && !SYSTEM_NAMES.contains(&n.to_lowercase().as_str()))
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    Ok(out)
}

/// Run your "move to folder" filters on the inbox.
fn run_filters(s: &mut Session, db: &Mutex<Connection>, acct: &Account) -> Result<(), String> {
    let moves = store::filter_moves(&db.lock().unwrap(), acct.id).map_err(|e| e.to_string())?;
    if moves.is_empty() {
        return Ok(());
    }
    s.select("INBOX").map_err(friendly)?;
    for (folder, uids) in moves {
        s.uid_mv(uid_set(&uids), &folder).map_err(|e| format!("Filter couldn't move mail to {folder}: {}", friendly(e)))?;
        store::delete_uids(&db.lock().unwrap(), acct.id, "inbox", &uids).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The local name for a folder's mail.
pub fn folder_kind(folder: &str) -> String {
    format!("folder:{folder}")
}

/// One sync round for one account: Inbox (newest 300) and Sent (newest 150), your folder list, your filters.
pub fn sync_account(db: &Mutex<Connection>, acct: &Account, auth: &Auth) -> Result<usize, String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    let mut added = sync_folder(&mut s, db, acct, "inbox", "INBOX", WINDOW)?;
    let folders = user_folders(&mut s).ok();
    if let Some(names) = &folders {
        store::set_folders(&db.lock().unwrap(), acct.id, names).map_err(|e| e.to_string())?;
    }
    store::reclassify(&db.lock().unwrap()).map_err(|e| e.to_string())?;
    run_filters(&mut s, db, acct)?;
    if let Some(sent) = sent_folder(&mut s) {
        added += sync_folder(&mut s, db, acct, "sent", &sent, 150)?;
    }
    // Your folders mirror the server: the newest of each, every time. Only new emails download, so later runs are quick.
    // One folder failing (renamed a moment ago, say) doesn't stop the rest.
    for name in folders.unwrap_or_default() {
        sync_folder(&mut s, db, acct, &folder_kind(&name), &name, FOLDER_WINDOW).ok();
    }
    {
        // People you've written to count as Important; your name comes from mail you sent.
        let d = db.lock().unwrap();
        store::contacts_from_sent(&d).map_err(|e| e.to_string())?;
        store::learn_name(&d, acct.id).map_err(|e| e.to_string())?;
    }
    s.logout().ok();
    Ok(added)
}

/// Bring one of your folders up to date (newest 200), when you open it.
/// How many of the newest emails each of your folders keeps here.
const FOLDER_WINDOW: usize = 200;

pub fn sync_one_folder(db: &Mutex<Connection>, acct: &Account, auth: &Auth, folder: &str) -> Result<usize, String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    let n = sync_folder(&mut s, db, acct, &folder_kind(folder), folder, FOLDER_WINDOW)?;
    s.logout().ok();
    Ok(n)
}

/// Folder names on the server are "modified UTF-7" (RFC 3501): "Dzieło" is "Dzie&AUI-o".
/// (The screen decodes them for display; this is the way back, for making a folder.)
pub fn imap_name(name: &str) -> String {
    use base64::Engine;
    let (mut out, mut wide) = (String::new(), Vec::<u16>::new());
    let flush = |wide: &mut Vec<u16>, out: &mut String| {
        if !wide.is_empty() {
            let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_be_bytes()).collect();
            out.push('&');
            out.push_str(&base64::engine::general_purpose::STANDARD_NO_PAD.encode(bytes).replace('/', ","));
            out.push('-');
            wide.clear();
        }
    };
    for c in name.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut wide, &mut out);
            if c == '&' { out.push_str("&-") } else { out.push(c) }
        } else {
            wide.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
    }
    flush(&mut wide, &mut out);
    out
}

pub fn create_folder(acct: &Account, auth: &Auth, name: &str) -> Result<(), String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    s.create(name).map_err(|e| format!("Couldn't make the folder: {}", friendly(e)))?;
    s.subscribe(name).ok();
    s.logout().ok();
    Ok(())
}

/// Move one email between folders on the server ("INBOX" works as a target too).
pub fn move_to(acct: &Account, auth: &Auth, from: &str, uid: u32, to: &str) -> Result<(), String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    s.select(from).map_err(friendly)?;
    s.uid_mv(uid.to_string(), to).map_err(friendly)?;
    s.logout().ok();
    Ok(())
}

/// The whole email, exactly as the server has it.
fn fetch_raw(acct: &Account, auth: &Auth, folder: &str, uid: u32) -> Result<Vec<u8>, String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    s.examine(folder).map_err(friendly)?;
    let f = s.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])").map_err(friendly)?;
    let raw = f.iter().find_map(|f| f.body()).ok_or("This email is no longer on the server.")?.to_vec();
    s.logout().ok();
    Ok(raw)
}

/// (html, text, attachment list, unsubscribe) for an email we only had the headers of.
pub fn fetch_body(acct: &Account, auth: &Auth, folder: &str, uid: u32) -> Result<(Option<String>, String, String, String), String> {
    let raw = fetch_raw(acct, auth, folder, uid)?;
    let m = MessageParser::default().parse(&raw).ok_or("Couldn't read this email.")?;
    Ok((html_of(&m), m.body_text(0).map(|t| t.to_string()).unwrap_or_default(), files_json(&m), unsub_of(&m)))
}

pub struct File {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// Download an email's attachments (all, or just one by its position in the list).
pub fn fetch_files(acct: &Account, auth: &Auth, folder: &str, uid: u32, only: Option<usize>) -> Result<Vec<File>, String> {
    let raw = fetch_raw(acct, auth, folder, uid)?;
    let m = MessageParser::default().parse(&raw).ok_or("Couldn't read this email.")?;
    let parts = attachment_parts(&m);
    let pick: Vec<&MessagePart> = match only {
        Some(i) => vec![*parts.get(i).ok_or("This attachment is gone.")?],
        None => parts,
    };
    Ok(pick.into_iter().map(|p| File { name: file_name(p), mime: mime(p), data: p.contents().to_vec() }).collect())
}

pub fn mark_seen(acct: &Account, auth: &Auth, folder: &str, uid: u32) -> Result<(), String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    s.select(folder).map_err(friendly)?;
    s.uid_store(uid.to_string(), "+FLAGS (\\Seen)").map_err(friendly)?;
    s.logout().ok();
    Ok(())
}

/// Archive = move out of the inbox (or a folder). Gmail: All Mail. iCloud and most others: Archive.
pub fn archive(acct: &Account, auth: &Auth, from: &str, uid: u32) -> Result<(), String> {
    let mut s = connect(&acct.host, acct.port, &acct.email, auth)?;
    let target = find_folder(&mut s, "\\Archive", &["Archive", "Archives"])
        .or_else(|| find_folder(&mut s, "\\All", &["[Gmail]/All Mail"]))
        .ok_or("This account has no Archive folder.")?;
    s.select(from).map_err(friendly)?;
    s.uid_mv(uid.to_string(), &target).map_err(friendly)?;
    s.logout().ok();
    Ok(())
}

// ---------- Sending ----------

pub fn smtp_host(acct: &Account) -> String {
    match acct.provider.as_str() {
        "icloud" => "smtp.mail.me.com".into(),
        "gmail" => "smtp.gmail.com".into(),
        // Personal Outlook.com / Hotmail addresses and work (Microsoft 365) accounts use different servers.
        "outlook" if ["outlook.", "hotmail.", "live.", "msn."].iter().any(|d| acct.email.to_lowercase().split('@').nth(1).is_some_and(|x| x.starts_with(d))) => {
            "smtp-mail.outlook.com".into()
        }
        "outlook" => "smtp.office365.com".into(),
        // ponytail: guess imap.x.com -> smtp.x.com; add an SMTP field if a provider breaks this.
        _ => acct.host.replacen("imap.", "smtp.", 1),
    }
}

pub struct Outgoing {
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub files: Vec<File>,
}

/// Most providers refuse emails over about 20–25 MB.
pub const MAX_FILES: usize = 20 * 1024 * 1024;

fn addresses(list: &str) -> Vec<&str> {
    list.split([',', ';']).map(str::trim).filter(|a| !a.is_empty()).collect()
}

/// A unique Message-ID on the sender's own domain. Emails without one look like spam.
fn new_message_id(from: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let domain = from.rsplit('@').next().unwrap_or("newmail.local");
    format!("<{t:x}.{}.{}@{domain}>", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Build the email. Plain text, plus attachments. ponytail: rich text when someone misses it.
pub fn build(from: &str, name: Option<&str>, out: &Outgoing) -> Result<lettre::Message, String> {
    use lettre::message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart};
    let parse = |a: &str| a.parse::<Mailbox>().map_err(|_| format!("“{a}” is not a valid email address."));
    if addresses(&out.to).is_empty() {
        return Err("Add at least one person in To.".into());
    }
    let sender = Mailbox::new(name.map(str::to_string).filter(|n| !n.trim().is_empty()), from.parse().map_err(|_| format!("“{from}” is not a valid email address."))?);
    let mut b = lettre::Message::builder()
        .from(sender)
        .message_id(Some(new_message_id(from)))
        .subject(out.subject.trim());
    for a in addresses(&out.to) {
        b = b.to(parse(a)?);
    }
    for a in addresses(&out.cc) {
        b = b.cc(parse(a)?);
    }
    if let Some(id) = &out.in_reply_to {
        b = b.in_reply_to(id.clone());
        b = b.references(match &out.references {
            Some(r) => format!("{r} {id}"),
            None => id.clone(),
        });
    }
    if out.files.iter().map(|f| f.data.len()).sum::<usize>() > MAX_FILES {
        return Err("The attachments are over 20 MB. Most mail servers refuse that; try fewer or smaller files.".into());
    }
    if out.files.is_empty() {
        return b.header(ContentType::TEXT_PLAIN).body(out.body.clone()).map_err(|e| e.to_string());
    }
    let mut parts = MultiPart::mixed().singlepart(SinglePart::plain(out.body.clone()));
    for f in &out.files {
        let ct = ContentType::parse(&f.mime).unwrap_or(ContentType::parse("application/octet-stream").unwrap());
        parts = parts.singlepart(Attachment::new(f.name.clone()).body(f.data.clone(), ct));
    }
    b.multipart(parts).map_err(|e| e.to_string())
}

/// Sends, and returns the email's Message-ID (to notice replies to it).
pub fn send(acct: &Account, auth: &Auth, out: &Outgoing) -> Result<String, String> {
    use lettre::transport::smtp::authentication::{Credentials, Mechanism};
    use lettre::{SmtpTransport, Transport};
    let email = build(&acct.email, acct.name.as_deref(), out)?;
    let host = smtp_host(acct);
    let mailer = SmtpTransport::starttls_relay(&host)
        .map_err(|e| format!("Can't reach {host}: {e}"))?
        .port(587)
        .credentials(Credentials::new(acct.email.clone(), match auth { Auth::Password(p) | Auth::Token(p) => p.clone() }))
        .authentication(match auth {
            Auth::Token(_) => vec![Mechanism::Xoauth2],
            Auth::Password(_) => vec![Mechanism::Plain, Mechanism::Login],
        })
        .timeout(Some(Duration::from_secs(120))) // attachments take a while on slow connections
        .build();
    mailer.send(&email).map_err(|e| {
        let s = e.to_string();
        if s.to_lowercase().contains("auth") { "The mail server didn't accept your login for sending.".into() } else { format!("Couldn't send: {s}") }
    })?;
    // Gmail files sent mail by itself. Everyone else: put a copy in Sent. Failing here is not worth an error: the email left.
    if acct.provider != "gmail" {
        if let Ok(mut s) = connect(&acct.host, acct.port, &acct.email, auth) {
            if let Some(sent) = sent_folder(&mut s) {
                s.append_with_flags(&sent, email.formatted(), &[imap::types::Flag::Seen]).ok();
            }
            s.logout().ok();
        }
    }
    Ok(email.headers().get_raw("Message-ID").unwrap_or_default().trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_newsletter() {
        let raw = b"From: Shop News <news@shop.com>\r\nTo: me@icloud.com\r\nSubject: Winter sale\r\n\
List-Unsubscribe: <mailto:u@shop.com>\r\nDate: Tue, 1 Dec 2026 10:00:00 +0000\r\n\
Content-Type: text/plain\r\n\r\nBig   savings\r\n  this week.\r\n";
        let m = parse(7, raw, true, false, 0).unwrap();
        assert_eq!(m.from_name, "Shop News");
        assert_eq!(m.from_addr, "news@shop.com");
        assert_eq!(m.subject, "Winter sale");
        assert_eq!(m.preview, "Big savings this week.");
        assert!(m.has_list);
        assert_eq!(m.unsub, "mailto:u@shop.com");
        assert_eq!(m.date, 1_796_119_200);
    }

    #[test]
    fn header_only_and_html_only() {
        let raw = b"From: anna@example.com\r\nSubject: Hi\r\nContent-Type: text/html\r\n\r\n<p>Hello <b>you</b></p>";
        let m = parse(1, raw, true, true, 5).unwrap();
        assert_eq!(m.from_name, "anna@example.com", "no display name falls back to address");
        assert!(m.html.unwrap().contains("<b>you</b>"));
        assert!(m.preview.contains("Hello"), "html converted to text for preview and search");
        assert_eq!(m.date, 5, "no Date header uses server date");
        let h = parse(2, b"From: a@b.com\r\nSubject: Big file\r\n\r\n", false, false, 0).unwrap();
        assert!(!h.body_loaded && h.text.is_empty());
    }

    #[test]
    fn builds_a_threaded_reply() {
        let out = Outgoing {
            to: "Anna <anna@example.com>; bob@example.com".into(),
            cc: "".into(),
            subject: "Re: Lunch".into(),
            body: "Sounds good!".into(),
            in_reply_to: Some("<b@x>".into()),
            references: Some("<a@x>".into()),
            files: vec![],
        };
        let raw = String::from_utf8(build("me@icloud.com", Some("Adam M"), &out).unwrap().formatted()).unwrap();
        assert!(raw.contains("Adam M") && raw.contains("<me@icloud.com>"), "sender shows your name");
        assert!(raw.contains("Message-ID: <") && raw.contains("@icloud.com>"), "every email gets an ID on our own domain");
        assert!(raw.contains("To: Anna <anna@example.com>, bob@example.com"));
        assert!(raw.contains("In-Reply-To: <b@x>"));
        assert!(raw.contains("References: <a@x> <b@x>"));
        assert!(raw.contains("Sounds good!"));
        let bad = Outgoing { to: "not an email".into(), ..out };
        assert!(build("me@icloud.com", None, &bad).unwrap_err().contains("not a valid"));
        let empty = Outgoing { to: " , ".into(), ..bad };
        assert!(build("me@icloud.com", None, &empty).unwrap_err().contains("Add at least one"));
    }

    #[test]
    fn attachments_go_out_and_come_back() {
        let out = Outgoing {
            to: "anna@example.com".into(), cc: "".into(), subject: "Photos".into(), body: "See attached.".into(),
            in_reply_to: None, references: None,
            files: vec![File { name: "trip.pdf".into(), mime: "application/pdf".into(), data: b"%PDF-1.4 hello".to_vec() }],
        };
        let raw = build("me@icloud.com", None, &out).unwrap().formatted();
        // Read our own email back like an incoming one.
        let m = parse(1, &raw, true, false, 0).unwrap();
        assert!(m.has_files && m.text.contains("See attached."));
        assert!(m.files.contains(r#""name":"trip.pdf""#) && m.files.contains("application/pdf"), "{}", m.files);
        let parsed = MessageParser::default().parse(&raw).unwrap();
        assert_eq!(attachment_parts(&parsed)[0].contents(), b"%PDF-1.4 hello");

        let big = Outgoing { files: vec![File { name: "x".into(), mime: "a/b".into(), data: vec![0; MAX_FILES + 1] }], ..out };
        assert!(build("me@icloud.com", None, &big).unwrap_err().contains("20 MB"));
    }

    #[test]
    fn pictures_inside_the_email_show_and_are_not_listed_as_files() {
        let raw = b"From: a@x.com\r\nSubject: Logo\r\nContent-Type: multipart/related; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html\r\n\r\n<p>Hi</p><img src=\"cid:logo@x\">\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Disposition: inline; filename=logo.png\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
        let m = parse(1, raw, true, false, 0).unwrap();
        let html = m.html.unwrap();
        assert!(html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\"") && !html.contains("cid:"), "{html}");
        assert!(!m.has_files, "an inline logo is not an attachment");
        let plain = parse(2, b"From: a@x.com\r\nSubject: Hi\r\n\r\njust text", true, false, 0).unwrap();
        assert!(plain.html.is_none(), "plain-text emails stay plain text");
    }

    #[test]
    fn attachment_names_cannot_escape_downloads() {
        let raw = b"From: a@x.com\r\nSubject: x\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\n\
Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"../../.bashrc\"\r\n\r\nevil\r\n--b--\r\n";
        let m = parse(1, raw, true, false, 0).unwrap();
        assert!(m.files.contains(r#""name":"bashrc""#), "{}", m.files);
        let headers_only = parse(1, b"From: a@x.com\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n", false, false, 0).unwrap();
        assert!(headers_only.has_files, "big email with files gets a paperclip before it's opened");
    }

    #[test]
    fn reply_headers_are_parsed() {
        let raw = b"From: a@x.com\r\nReply-To: list@x.com\r\nMessage-ID: <m1@x>\r\nReferences: <r0@x>\r\n <r1@x>\r\nSubject: Hi\r\n\r\nyo";
        let m = parse(1, raw, true, false, 0).unwrap();
        assert_eq!(m.msg_id.as_deref(), Some("<m1@x>"));
        assert_eq!(m.refs.as_deref(), Some("<r0@x> <r1@x>"));
        assert_eq!(m.reply_to.as_deref(), Some("list@x.com"));
    }

    #[test]
    fn unsubscribe_prefers_one_click_and_replies_find_their_conversation() {
        let raw = b"From: news@shop.com\r\nList-Unsubscribe: <mailto:u@shop.com?subject=bye>,\r\n <https://shop.com/u/1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nIn-Reply-To: <p@x>\r\n\r\nhi";
        let m = parse(1, raw, true, true, 0).unwrap();
        assert_eq!(m.unsub, "post:https://shop.com/u/1");
        assert_eq!(m.refs.as_deref(), Some("<p@x>"), "In-Reply-To alone still links the reply");
        let m = parse(1, b"From: a@b.com\r\nList-Unsubscribe: <https://shop.com/u>\r\nReferences: <r@x> <p@x>\r\nIn-Reply-To: <p@x>\r\n\r\nhi", true, true, 0).unwrap();
        assert_eq!((m.unsub.as_str(), m.refs.as_deref()), ("https://shop.com/u", Some("<r@x> <p@x>")));
    }

    #[test]
    fn folder_names_with_polish_letters() {
        assert_eq!(imap_name("Dzieło Pomocy"), "Dzie&AUI-o Pomocy", "the name Gmail gave a real folder");
        assert_eq!(imap_name("Rachunki & Paragony"), "Rachunki &- Paragony");
        assert_eq!(imap_name("Żółć"), "&AXsA8wFCAQc-");
        assert_eq!(imap_name("Plain"), "Plain");
    }
}

