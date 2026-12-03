// No terminal window next to the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod oauth;
mod rules;
mod store;
mod sync;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sync::Auth;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

struct App {
    db: Arc<Mutex<Connection>>,
    syncing: Arc<Mutex<()>>,
}

// Kept from the app's first name, so saved passwords are still found after the rename to Inlet.
const KEYCHAIN: &str = "NewMail";

/// Passwords read from the Keychain, kept in memory until the app quits.
/// Each Keychain read can make macOS show a prompt, so we read once per launch.
static PASSWORDS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

fn password(email: &str) -> Result<String, String> {
    if let Some(p) = PASSWORDS.lock().unwrap().get(email) {
        return Ok(p.clone());
    }
    let p = keyring::Entry::new(KEYCHAIN, email)
        .and_then(|e| e.get_password())
        .map_err(|_| format!("No saved password for {email}. Remove and add the account again."))?;
    PASSWORDS.lock().unwrap().insert(email.to_string(), p.clone());
    Ok(p)
}

/// Outlook access tokens live about an hour; keep the current one per account.
static TOKENS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, (String, std::time::Instant)>>> =
    std::sync::LazyLock::new(Default::default);

fn save_secret(email: &str, secret: &str) -> Result<(), String> {
    keyring::Entry::new(KEYCHAIN, email).and_then(|k| k.set_password(secret)).map_err(|e| format!("Couldn't save to Keychain: {e}"))?;
    PASSWORDS.lock().unwrap().insert(email.to_string(), secret.to_string());
    Ok(())
}

/// How to log in to this account right now: its app password, or a fresh Microsoft token for Outlook.
fn auth(acct: &store::Account) -> Result<Auth, String> {
    let saved = password(&acct.email)?;
    if acct.provider != "outlook" {
        return Ok(Auth::Password(saved));
    }
    if let Some((token, until)) = TOKENS.lock().unwrap().get(&acct.email) {
        if std::time::Instant::now() < *until {
            return Ok(Auth::Token(token.clone()));
        }
    }
    let secret: oauth::Secret = serde_json::from_str(&saved).map_err(|_| "Outlook sign-in is missing. Remove the account and sign in again.")?;
    let t = oauth::refresh(&secret)?;
    // Microsoft hands out a new refresh token each time; keep the newest.
    save_secret(&acct.email, &serde_json::to_string(&t.secret).map_err(err)?).ok();
    TOKENS.lock().unwrap().insert(acct.email.clone(), (t.access_token.clone(), t.expires));
    Ok(Auth::Token(t.access_token))
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Run blocking work (network, disk) off the UI thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

// ---------- Accounts ----------

#[tauri::command]
fn list_accounts(app: State<App>) -> Result<Vec<store::Account>, String> {
    store::accounts(&app.db.lock().unwrap()).map_err(err)
}

#[tauri::command]
async fn add_account(app: State<'_, App>, email: String, password: String, provider: String, host: Option<String>) -> Result<(), String> {
    let email = email.trim().to_string();
    let password: String = password.chars().filter(|c| !c.is_whitespace()).collect(); // app passwords are often pasted with spaces
    if email.is_empty() || password.is_empty() {
        return Err("Fill in your email and app password.".into());
    }
    let (host, port) = match sync::provider(&provider) {
        Some(p) => (p.host.to_string(), p.port),
        None => (host.filter(|h| !h.trim().is_empty()).ok_or("Fill in the mail server (IMAP) address.")?.trim().to_string(), 993),
    };
    // Check the login works before saving anything.
    let (h, e, p) = (host.clone(), email.clone(), password.clone());
    blocking(move || sync::connect(&h, port, &e, &Auth::Password(p)).map(|mut s| { s.logout().ok(); })).await?;

    save_secret(&email, &password)?;
    store::add_account(&app.db.lock().unwrap(), &email, &provider, &host, port).map_err(|e| {
        if e.to_string().contains("UNIQUE") { "This account is already added.".to_string() } else { e.to_string() }
    })?;
    Ok(())
}

/// Outlook: "Sign in with Microsoft" in the browser, then check the mailbox opens.
#[tauri::command]
async fn add_outlook(app: State<'_, App>, email: String, client_id: String) -> Result<(), String> {
    let (email, client_id) = (email.trim().to_string(), client_id.trim().to_string());
    if email.is_empty() || client_id.is_empty() {
        return Err("Fill in your Outlook email and the Microsoft app ID.".into());
    }
    let (e, c) = (email.clone(), client_id.clone());
    let t = blocking(move || oauth::sign_in(&c, &e, |url| { open_url(url).ok(); })).await?;
    let p = sync::provider("outlook").unwrap();
    let (e, token) = (email.clone(), t.access_token.clone());
    blocking(move || sync::connect(p.host, p.port, &e, &Auth::Token(token)).map(|mut s| { s.logout().ok(); })).await?;

    save_secret(&email, &serde_json::to_string(&t.secret).map_err(err)?)?;
    TOKENS.lock().unwrap().insert(email.clone(), (t.access_token, t.expires));
    store::add_account(&app.db.lock().unwrap(), &email, "outlook", p.host, p.port).map_err(|e| {
        if e.to_string().contains("UNIQUE") { "This account is already added.".to_string() } else { e.to_string() }
    })?;
    Ok(())
}

#[tauri::command]
fn remove_account(app: State<App>, id: i64) -> Result<(), String> {
    let db = app.db.lock().unwrap();
    let acct = store::account(&db, id).map_err(err)?;
    PASSWORDS.lock().unwrap().remove(&acct.email);
    TOKENS.lock().unwrap().remove(&acct.email);
    if let Ok(k) = keyring::Entry::new(KEYCHAIN, &acct.email) {
        k.delete_credential().ok();
    }
    store::remove_account(&db, id).map_err(err)
}

// ---------- Sync ----------

#[derive(Serialize, Clone)]
struct SyncReport {
    added: usize,
    errors: Vec<String>,
}

fn sync_now(handle: &tauri::AppHandle, db: &Arc<Mutex<Connection>>, lock: &Arc<Mutex<()>>) -> SyncReport {
    let Ok(_one_at_a_time) = lock.try_lock() else { return SyncReport { added: 0, errors: vec![] } };
    let before = store::newest_id(&db.lock().unwrap());
    let accounts = store::accounts(&db.lock().unwrap()).unwrap_or_default();
    let mut report = SyncReport { added: 0, errors: vec![] };
    for a in &accounts {
        match auth(a).and_then(|p| sync::sync_account(db, a, &p)) {
            Ok(n) => report.added += n,
            Err(e) => report.errors.push(format!("{}: {e}", a.email)),
        }
    }
    let (fresh, woke) = {
        let d = db.lock().unwrap();
        store::reclassify(&d).ok();
        store::apply_followups(&d).ok();
        (store::fresh_needs(&d, before).unwrap_or_default(), store::wake_snoozed(&d).unwrap_or_default())
    };
    notify(handle, &fresh, &woke);
    report
}

/// A Mac notification for new "Needs you" mail and for snoozed mail coming back. Newsletters stay quiet.
/// Nothing while you're looking at Inlet: you can already see it.
fn notify(handle: &tauri::AppHandle, fresh: &[(String, String)], woke: &[(String, String)]) {
    use tauri_plugin_notification::NotificationExt;
    if handle.get_webview_window("main").and_then(|w| w.is_focused().ok()).unwrap_or(false) {
        return;
    }
    let show = |title: &str, body: &str| {
        handle.notification().builder().title(title).body(body).show().ok();
    };
    let names = |l: &[(String, String)]| l.iter().take(3).map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ");
    match fresh {
        [] => {}
        [(from, subject)] => show(from, subject),
        many => show(&format!("{} new emails need you", many.len()), &names(many)),
    }
    match woke {
        [] => {}
        [(from, subject)] => show("Back from snooze", &format!("{from}: {subject}")),
        many => show(&format!("{} emails are back from snooze", many.len()), &names(many)),
    }
}

#[tauri::command]
async fn sync(handle: tauri::AppHandle, app: State<'_, App>) -> Result<SyncReport, String> {
    let (db, lock) = (app.db.clone(), app.syncing.clone());
    blocking(move || Ok(sync_now(&handle, &db, &lock))).await
}

// ---------- Mail ----------

#[derive(Serialize)]
struct Listing {
    rows: Vec<store::Row>,
    counts: store::Counts,
}

#[tauri::command]
fn list_messages(app: State<App>, mailbox: String, account: Option<i64>, query: String) -> Result<Listing, String> {
    let db = app.db.lock().unwrap();
    let rows = store::list(&db, &mailbox, account, &query).map_err(err)?;
    let counts = store::counts(&db).map_err(err)?;
    Ok(Listing { rows, counts })
}

#[derive(Serialize)]
struct Opened {
    account_id: i64,
    sent: bool,
    cc_addr: String,
    reply_addr: String,
    /// Everyone else on the email, for Reply all (never you, never the person in To).
    reply_all_cc: String,
    files: serde_json::Value,
    text: String,
    from_name: String,
    from_addr: String,
    to_addr: String,
    subject: String,
    date: i64,
    html: String,
    /// Plain-text email: the screen can show it in dark mode. HTML emails keep their own (light) design.
    plain: bool,
    has_remote_images: bool,
    /// Spy pixels removed from this email (always, even after "Load images").
    trackers: usize,
    /// Links whose click tracking was removed.
    links_cleaned: usize,
    /// The sender is in your contacts.
    saved_contact: bool,
    /// "post" (one click), "mailto", "web", or "" when there's no way to unsubscribe.
    unsubscribe: &'static str,
}

/// Known open-tracking services. ponytail: a short list plus the 1-pixel rule catches most; grow it when one slips by.
const TRACKERS: &[&str] = &[
    "mailtrack.io", "mixmax.com", "yesware.com", "getnotify.com", "bananatag.com", "mailfoogae.appspot.com",
    "superhuman.com", "/wf/open", "/track/open", "/open.gif", "/open.php", "pixel.gif",
];

/// Remove tracking pixels: remote images that are tiny, hidden, or come from a tracking service.
/// Works on ammonia's clean output, where tags are lower-case and attributes always use double quotes.
fn strip_trackers(html: &str) -> (String, usize) {
    let (mut out, mut rest, mut n) = (String::with_capacity(html.len()), html, 0);
    while let Some(i) = rest.find("<img") {
        let end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = rest[i..end].to_lowercase().replace(' ', "");
        let tiny = ["width=\"1\"", "width=\"0\"", "height=\"1\"", "height=\"0\"", "display:none", "width:1px", "height:1px", "width:0px", "height:0px"];
        let tracker = tag.contains("http") && (tiny.iter().any(|t| tag.contains(t)) || TRACKERS.iter().any(|t| tag.contains(t)));
        out.push_str(&rest[..i]);
        if tracker { n += 1 } else { out.push_str(&rest[i..end]) }
        rest = &rest[end..];
    }
    out.push_str(rest);
    (out, n)
}

/// Query parameters that only tell the sender you clicked (and where you came from).
fn is_tracking_param(k: &str) -> bool {
    let k = k.to_lowercase();
    k.starts_with("utm_")
        || ["fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "igshid", "mc_cid", "mc_eid", "_hsenc", "_hsmi",
            "mkt_tok", "oly_anon_id", "oly_enc_id", "vero_id", "vero_conv", "ck_subscriber_id", "_kx", "trk", "trkcampaign", "s_cid"]
            .contains(&k.as_str())
}

/// Redirect pages that carry the real address in a parameter: (host ends with, parameter).
const REDIRECTS: &[(&str, &str)] = &[
    ("google.com", "q"), ("google.com", "url"), ("facebook.com", "u"), ("safelinks.protection.outlook.com", "url"),
    ("linkedin.com", "url"), ("slack-redir.net", "url"), ("youtube.com", "q"), ("out.reddit.com", "url"), ("steamcommunity.com", "url"),
];

/// Take the click tracking out of a link: go straight past known redirect pages and drop tracking parameters.
/// ponytail: newsletter click-trackers (Mailchimp, SendGrid…) keep the real address on their server, so those pass through.
fn clean_link(link: &str) -> String {
    let Ok(mut u) = url::Url::parse(link) else { return link.to_string() };
    if u.scheme() != "https" && u.scheme() != "http" {
        return link.to_string();
    }
    let host = u.host_str().unwrap_or("").to_lowercase();
    let target = u.query_pairs().find(|(k, v)| {
        REDIRECTS.iter().any(|(h, p)| (host == *h || host.ends_with(&format!(".{h}"))) && k == p) && (v.starts_with("https://") || v.starts_with("http://"))
    });
    if let Some((_, to)) = target {
        return clean_link(&to);
    }
    let pairs: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let keep: Vec<_> = pairs.iter().filter(|(k, _)| !is_tracking_param(k)).collect();
    if keep.len() == pairs.len() {
        return link.to_string();
    }
    if keep.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(keep);
    }
    u.to_string()
}

/// Plain text, escaped. The quoted earlier email ("On … wrote:", "> …") goes in a fold, like Gmail's HTML quotes.
fn plain_html(text: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let lines: Vec<&str> = text.lines().collect();
    let quote = lines.iter().position(|l| {
        let t = l.trim();
        t.starts_with('>') || t.ends_with("wrote:") || t.ends_with("pisze:") || t.ends_with("napisał(a):")
    });
    match quote {
        Some(i) if lines[..i].iter().any(|l| !l.trim().is_empty()) => format!(
            "<pre class=\"plain\">{}</pre><div class=\"gmail_quote\"><pre class=\"plain\">{}</pre></div>",
            esc(lines[..i].join("\n").trim_end()),
            esc(&lines[i..].join("\n"))
        ),
        _ => format!("<pre class=\"plain\">{}</pre>", esc(text)),
    }
}

/// Clean email HTML so nothing in it can run, then wrap it in a page that blocks remote loads
/// (tracking pixels) unless you ask for images.
fn render(html: Option<&str>, text: &str, load_images: bool) -> (String, bool, usize, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cleaned = Arc::new(AtomicUsize::new(0));
    let count = cleaned.clone();
    let body = match html {
        Some(h) => ammonia::Builder::default()
            .attribute_filter(move |el, attr, value| {
                if el == "a" && attr == "href" {
                    let clean = clean_link(value);
                    if clean != value {
                        count.fetch_add(1, Ordering::Relaxed);
                        return Some(clean.into());
                    }
                }
                Some(value.into())
            })
            .add_tags(&["style", "center", "font"])
            .add_tag_attributes("blockquote", &["type"]) // type="cite": Apple Mail's quote, folded on screen
            .rm_clean_content_tags(&["style"])
            .add_generic_attributes(&["style", "align", "valign", "bgcolor", "width", "height", "border", "cellpadding", "cellspacing", "color", "face", "size", "class", "dir"])
            .add_url_schemes(&["cid", "data"])
            .link_rel(Some("noopener noreferrer"))
            .clean(h)
            .to_string(),
        None => plain_html(text),
    };
    let (body, trackers) = strip_trackers(&body);
    let lower = body.to_lowercase();
    let remote = lower.contains("src=\"http") || lower.contains("url(http") || lower.contains("url('http") || lower.contains("url(\"http");
    let img = if load_images { "data: cid: https: http:" } else { "data: cid:" };
    // Plain text follows light/dark mode. HTML emails are designed for white paper, so they stay light.
    let (class, scheme) = if html.is_none() { ("plain", "light dark") } else { ("", "light") };
    let page = format!(
        r#"<!DOCTYPE html><html class="{class}"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src {img}; font-src data:">
<meta name="color-scheme" content="{scheme}">
<style>
  html {{ font: 14px/1.6 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif; color: #1d1d1f; }}
  body {{ margin: 0; padding: 0 2px; overflow-wrap: anywhere; }}
  img {{ max-width: 100%; height: auto; }}
  a {{ color: #2457f5; }}
  pre.plain {{ white-space: pre-wrap; font: inherit; margin: 0; }}
  @media (prefers-color-scheme: dark) {{
    html.plain {{ color: #e8e8ed; }}
    html.plain a {{ color: #7ea2ff; }}
  }}
</style></head><body>{body}</body></html>"#
    );
    (page, remote, trackers, cleaned.load(Ordering::Relaxed))
}

#[tauri::command]
async fn open_message(app: State<'_, App>, id: i64, load_images: bool) -> Result<Opened, String> {
    let db = app.db.clone();
    let (full, acct) = {
        let d = db.lock().unwrap();
        let full = store::get(&d, id).map_err(err)?.ok_or("This email is gone.")?;
        let acct = store::account(&d, full.account_id).map_err(err)?;
        store::mark_seen(&d, id).map_err(err)?;
        (full, acct)
    };
    let (mut html, mut text) = (full.html.clone(), full.text.clone());
    let mut files = full.files.clone();
    let mut unsub = full.unsub.clone();
    // Fetch the full email if we only had its headers, if it was saved before pictures inside emails worked,
    // or if it's a newsletter saved before Unsubscribe existed.
    if !full.body_loaded || html.as_deref().is_some_and(|h| h.contains("cid:")) || (full.has_list && unsub.is_none()) {
        let (a, folder, uid) = (acct.clone(), full.folder.clone(), full.uid);
        let (h, t, f, u) = blocking(move || sync::fetch_body(&a, &auth(&a)?, &folder, uid)).await?;
        store::set_body(&db.lock().unwrap(), id, h.as_deref(), &t, &f, &u).map_err(err)?;
        (html, text, files, unsub) = (h, t, f, Some(u));
    }
    let me = acct.email.to_lowercase();
    // Tell the server it's read, in the background. A failure here only means it shows unread on your phone.
    if !full.seen {
        let (a, folder, uid) = (acct, full.folder.clone(), full.uid);
        tauri::async_runtime::spawn_blocking(move || auth(&a).and_then(|p| sync::mark_seen(&a, &p, &folder, uid)));
    }

    let sent = full.kind == "sent";
    // Replying to your own sent email goes to the people you wrote to.
    let reply_addr = if sent { full.to_addr.clone() } else { full.reply_to.clone().unwrap_or_else(|| full.from_addr.clone()) };
    let plain = html.is_none();
    let (page, has_remote_images, trackers, links_cleaned) = render(html.as_deref(), &text, load_images);
    let saved_contact = store::is_saved_contact(&db.lock().unwrap(), &full.from_addr);
    let unsubscribe = match unsub.as_deref().unwrap_or("") {
        u if u.starts_with("post:") => "post",
        u if u.starts_with("mailto:") => "mailto",
        u if u.starts_with("https://") => "web",
        _ => "",
    };
    Ok(Opened {
        account_id: full.account_id,
        sent,
        cc_addr: full.cc_addr.clone(),
        reply_all_cc: reply_all_cc(&me, &reply_addr, &[&full.to_addr, &full.cc_addr]),
        files: serde_json::from_str(&files).unwrap_or_default(),
        reply_addr,
        text: text.chars().take(20_000).collect(),
        from_name: full.from_name, from_addr: full.from_addr, to_addr: full.to_addr, subject: full.subject, date: full.date, html: page, plain, has_remote_images, trackers, links_cleaned, saved_contact, unsubscribe })
}

/// The rest of the conversation, oldest first.
#[tauri::command]
fn conversation(app: State<App>, id: i64) -> Result<Vec<store::Row>, String> {
    store::conversation(&app.db.lock().unwrap(), id).map_err(err)
}

/// Undo %XX in a mailto link's parts.
fn pct(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => { out.push(c); i += 3; }
            (c, _) => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Leave a mailing list the way it asks: one click, an email, or its web page.
#[tauri::command]
async fn unsubscribe(app: State<'_, App>, id: i64) -> Result<String, String> {
    let (full, acct) = {
        let d = app.db.lock().unwrap();
        let full = store::get(&d, id).map_err(err)?.ok_or("This email is gone.")?;
        let acct = store::account(&d, full.account_id).map_err(err)?;
        (full, acct)
    };
    let how = full.unsub.unwrap_or_default();
    let done = format!("Unsubscribed from {}", full.from_name);
    if let Some(url) = how.strip_prefix("post:") {
        let (url, name) = (url.to_string(), full.from_name.clone());
        blocking(move || {
            let tls = native_tls::TlsConnector::new().map_err(err)?;
            let agent = ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout(std::time::Duration::from_secs(30)).build();
            agent.post(&url).send_form(&[("List-Unsubscribe", "One-Click")]).map_err(|e| format!("{name} didn't accept it ({e}). Try again later."))?;
            Ok(())
        })
        .await?;
        Ok(done)
    } else if let Some(rest) = how.strip_prefix("mailto:") {
        let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
        let field = |k: &str| query.split('&').find_map(|kv| kv.strip_prefix(k)).map(pct);
        let out = sync::Outgoing {
            to: pct(to),
            cc: String::new(),
            subject: field("subject=").unwrap_or_else(|| "unsubscribe".into()),
            body: field("body=").unwrap_or_else(|| "unsubscribe".into()),
            in_reply_to: None,
            references: None,
            files: vec![],
        };
        blocking(move || sync::send(&acct, &auth(&acct)?, &out)).await?;
        Ok(done)
    } else if how.starts_with("https://") {
        open_url(&how)?;
        Ok("Finish unsubscribing on the page that just opened".into())
    } else {
        Err("This email has no unsubscribe link.".into())
    }
}

#[tauri::command]
async fn archive(app: State<'_, App>, id: i64) -> Result<(), String> {
    let db = app.db.clone();
    let (full, acct) = {
        let d = db.lock().unwrap();
        let full = store::get(&d, id).map_err(err)?.ok_or("This email is gone.")?;
        if full.kind == "sent" {
            return Err("Sent emails can't be archived.".into());
        }
        let acct = store::account(&d, full.account_id).map_err(err)?;
        (full, acct)
    };
    blocking(move || sync::archive(&acct, &auth(&acct)?, &full.folder, full.uid)).await?;
    let d = db.lock().unwrap();
    store::delete(&d, id).map_err(err)
}

/// Everyone on the email except you and the people already in To. Duplicates removed, order kept.
fn reply_all_cc(me: &str, to: &str, lists: &[&str]) -> String {
    let skip: Vec<String> = to.split(',').map(|a| a.trim().to_lowercase()).chain([me.to_string()]).collect();
    let mut out: Vec<String> = Vec::new();
    for a in lists.iter().flat_map(|l| l.split(',')).map(|a| a.trim().to_lowercase()) {
        if a.contains('@') && !skip.contains(&a) && !out.contains(&a) {
            out.push(a);
        }
    }
    out.join(", ")
}

// ---------- Attachments ----------

/// A file as the screen sends it: the bytes are base64 text.
#[derive(Serialize, Deserialize)]
struct FileData {
    name: String,
    mime: String,
    data: String,
}

impl FileData {
    fn from_file(f: sync::File) -> Self {
        FileData { name: f.name, mime: f.mime, data: B64.encode(f.data) }
    }
    fn into_file(self) -> Result<sync::File, String> {
        let data = B64.decode(self.data).map_err(|_| format!("Couldn't read “{}”.", self.name))?;
        Ok(sync::File { name: self.name, mime: self.mime, data })
    }
}

fn place_of(app: &State<'_, App>, id: i64) -> Result<(store::Account, String, u32), String> {
    let d = app.db.lock().unwrap();
    let full = store::get(&d, id).map_err(err)?.ok_or("This email is gone.")?;
    Ok((store::account(&d, full.account_id).map_err(err)?, full.folder, full.uid))
}

/// All of an email's files, for Forward.
#[tauri::command]
async fn message_files(app: State<'_, App>, id: i64) -> Result<Vec<FileData>, String> {
    let (acct, folder, uid) = place_of(&app, id)?;
    let files = blocking(move || sync::fetch_files(&acct, &auth(&acct)?, &folder, uid, None)).await?;
    Ok(files.into_iter().map(FileData::from_file).collect())
}

/// Save one attachment to Downloads. Documents and pictures open right away; anything else
/// (apps, scripts, archives) is only shown in Finder, so a bad file can't start by itself.
#[tauri::command]
async fn save_attachment(app: State<'_, App>, handle: tauri::AppHandle, id: i64, index: usize) -> Result<String, String> {
    let (acct, folder, uid) = place_of(&app, id)?;
    let downloads = handle.path().download_dir().map_err(err)?;
    let mut files = blocking(move || sync::fetch_files(&acct, &auth(&acct)?, &folder, uid, Some(index))).await?;
    let f = files.pop().ok_or("This attachment is gone.")?;
    let path = free_path(&downloads, &f.name);
    std::fs::write(&path, &f.data).map_err(|e| format!("Couldn't save to Downloads: {e}"))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    const SAFE: &[&str] = &[
        "pdf", "png", "jpg", "jpeg", "gif", "heic", "webp", "tif", "tiff", "txt", "csv", "rtf", "doc", "docx", "xls", "xlsx", "ppt",
        "pptx", "pages", "numbers", "key", "ics", "vcf", "eml", "mp3", "m4a", "wav", "mp4", "mov",
    ];
    reveal_or_open(&path, !SAFE.contains(&ext.as_str())).ok();
    Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// "report.pdf", then "report (1).pdf", "report (2).pdf"… never overwrite.
fn free_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = std::path::Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("attachment");
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    (0..)
        .map(|i| dir.join(if i == 0 { format!("{stem}{ext}") } else { format!("{stem} ({i}){ext}") }))
        .find(|p| !p.exists())
        .unwrap()
}

#[tauri::command]
fn draft_files(app: State<App>, id: i64) -> Result<Vec<FileData>, String> {
    let json = store::draft_files(&app.db.lock().unwrap(), id).map_err(err)?;
    Ok(serde_json::from_str(&json).unwrap_or_default())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send(app: State<'_, App>, account: i64, to: String, cc: String, subject: String, body: String, reply_to_id: Option<i64>, draft_id: Option<i64>, files: Vec<FileData>, remind_at: Option<i64>) -> Result<(), String> {
    let (acct, original) = {
        let d = app.db.lock().unwrap();
        let acct = store::account(&d, account).map_err(err)?;
        let original = match reply_to_id {
            Some(id) => store::get(&d, id).map_err(err)?,
            None => None,
        };
        (acct, original)
    };
    let out = sync::Outgoing {
        to,
        cc,
        subject,
        body,
        in_reply_to: original.as_ref().and_then(|o| o.msg_id.clone()),
        references: original.and_then(|o| o.refs),
        files: files.into_iter().map(FileData::into_file).collect::<Result<_, _>>()?,
    };
    let msg_id = blocking(move || sync::send(&acct, &auth(&acct)?, &out)).await?;
    if let (Some(due), false) = (remind_at, msg_id.is_empty()) {
        store::add_followup(&app.db.lock().unwrap(), &msg_id, due).map_err(err)?;
    }
    if let Some(id) = draft_id {
        store::delete_draft(&app.db.lock().unwrap(), id).map_err(err)?;
    }
    Ok(())
}

// ---------- Drafts (saved on this Mac while you type) ----------

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn save_draft(app: State<App>, id: Option<i64>, account: i64, to: String, cc: String, subject: String, body: String, reply_to_id: Option<i64>, files: Option<Vec<FileData>>) -> Result<i64, String> {
    let updated = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let d = store::Draft { id: id.unwrap_or(0), account_id: account, to_addr: to, cc_addr: cc, subject, body, reply_to_id, updated, has_files: false };
    let files = files.map(|f| serde_json::to_string(&f)).transpose().map_err(err)?;
    store::save_draft(&app.db.lock().unwrap(), &d, files.as_deref()).map_err(err)
}

#[tauri::command]
fn list_drafts(app: State<App>, account: Option<i64>) -> Result<Vec<store::Draft>, String> {
    store::drafts(&app.db.lock().unwrap(), account).map_err(err)
}

#[tauri::command]
fn delete_draft(app: State<App>, id: i64) -> Result<(), String> {
    store::delete_draft(&app.db.lock().unwrap(), id).map_err(err)
}

#[tauri::command]
fn set_sender_box(app: State<App>, addr: String, mailbox: String) -> Result<(), String> {
    if mailbox != "needs" && mailbox != "other" {
        return Err("Unknown box".into());
    }
    store::set_sender_rule(&app.db.lock().unwrap(), &addr, &mailbox).map_err(err)
}

#[derive(Serialize)]
struct SenderRule {
    addr: String,
    mailbox: String,
}

// ---------- Inbox names, folders, filters ----------

#[tauri::command]
fn rename_account(app: State<App>, id: i64, label: String) -> Result<(), String> {
    store::rename_account(&app.db.lock().unwrap(), id, &label).map_err(err)
}

#[tauri::command]
fn list_folders(app: State<App>) -> Result<Vec<store::Folder>, String> {
    store::folders(&app.db.lock().unwrap()).map_err(err)
}

/// Fetch a folder's newest mail from the server (when you open it).
#[tauri::command]
async fn sync_folder(app: State<'_, App>, account: i64, folder: String) -> Result<usize, String> {
    let db = app.db.clone();
    let acct = store::account(&db.lock().unwrap(), account).map_err(err)?;
    blocking(move || sync::sync_one_folder(&db, &acct, &auth(&acct)?, &folder)).await
}

#[tauri::command]
/// Returns the folder's name as the server knows it (Polish letters encoded), to move mail into it.
async fn create_folder(app: State<'_, App>, account: i64, name: String) -> Result<String, String> {
    let name = sync::imap_name(name.trim());
    if name.is_empty() {
        return Err("Give the folder a name.".into());
    }
    let acct = store::account(&app.db.lock().unwrap(), account).map_err(err)?;
    let n = name.clone();
    blocking(move || sync::create_folder(&acct, &auth(&acct)?, &n)).await?;
    store::add_folder(&app.db.lock().unwrap(), account, &name).map_err(err)?;
    Ok(name)
}

/// Move an email to one of your folders, or back to the inbox ("INBOX").
#[tauri::command]
async fn move_message(app: State<'_, App>, id: i64, folder: String) -> Result<(), String> {
    let db = app.db.clone();
    let (full, acct) = {
        let d = db.lock().unwrap();
        let full = store::get(&d, id).map_err(err)?.ok_or("This email is gone.")?;
        let acct = store::account(&d, full.account_id).map_err(err)?;
        (full, acct)
    };
    if full.kind == "sent" {
        return Err("Sent emails stay in Sent.".into());
    }
    blocking(move || sync::move_to(&acct, &auth(&acct)?, &full.folder, full.uid, &folder)).await?;
    let d = db.lock().unwrap();
    store::delete(&d, id).map_err(err)
}

#[tauri::command]
fn list_filters(app: State<App>) -> Result<Vec<store::Filter>, String> {
    store::filters(&app.db.lock().unwrap()).map_err(err)
}

/// `target`: "needs", "other" or "folder:<name>" (folders need the account).
#[tauri::command]
fn add_filter(app: State<App>, field: String, value: String, account: Option<i64>, target: String) -> Result<(), String> {
    if field != "from" && field != "subject" {
        return Err("Unknown filter field.".into());
    }
    if value.trim().is_empty() {
        return Err("Type what the filter should look for.".into());
    }
    let folder = target.strip_prefix("folder:");
    if !(target == "needs" || target == "other" || (folder.is_some_and(|f| !f.is_empty()) && account.is_some())) {
        return Err("Pick where the mail should go.".into());
    }
    store::add_filter(&app.db.lock().unwrap(), &field, &value, if folder.is_some() { account } else { None }, &target).map_err(err)
}

#[tauri::command]
fn delete_filter(app: State<App>, id: i64) -> Result<(), String> {
    store::delete_filter(&app.db.lock().unwrap(), id).map_err(err)
}

/// Hide an email until `until` (unix time); 0 brings it back now. Only on this Mac: the server is untouched.
#[tauri::command]
fn snooze(app: State<App>, id: i64, until: i64) -> Result<(), String> {
    store::snooze(&app.db.lock().unwrap(), id, until).map_err(err)
}

#[tauri::command]
fn sender_rules(app: State<App>) -> Result<Vec<SenderRule>, String> {
    let rules = store::sender_rules(&app.db.lock().unwrap()).map_err(err)?;
    Ok(rules.into_iter().map(|(addr, mailbox)| SenderRule { addr, mailbox }).collect())
}

#[tauri::command]
fn forget_sender(app: State<App>, addr: String) -> Result<(), String> {
    store::forget_sender_rule(&app.db.lock().unwrap(), &addr).map_err(err)
}

/// Links in emails open in your normal browser, never inside the app.
#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    let lower = url.to_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")) {
        return Err("Only web and email links can be opened.".into());
    }
    open_url(&clean_link(&url))
}

// ---------- Contacts ----------

#[tauri::command]
fn list_people(app: State<App>) -> Result<Vec<store::Person>, String> {
    store::people(&app.db.lock().unwrap()).map_err(err)
}

#[tauri::command]
fn save_contact(app: State<App>, addr: String, name: String) -> Result<(), String> {
    if !addr.contains('@') {
        return Err("That's not an email address.".into());
    }
    store::save_contact(&app.db.lock().unwrap(), &addr, name.trim()).map_err(err)
}

#[tauri::command]
fn remove_contact(app: State<App>, addr: String) -> Result<(), String> {
    store::remove_contact(&app.db.lock().unwrap(), &addr).map_err(err)
}

/// Hand a web address or a file to the system's default app.
fn open_url(target: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let cmd = ("open", vec![target]);
    #[cfg(target_os = "windows")]
    let cmd = ("rundll32", vec!["url.dll,FileProtocolHandler", target]);
    #[cfg(target_os = "linux")]
    let cmd = ("xdg-open", vec![target]);
    std::process::Command::new(cmd.0).args(cmd.1).spawn().map(|_| ()).map_err(err)
}

fn reveal_or_open(path: &std::path::Path, reveal: bool) -> Result<(), String> {
    let p = path.to_string_lossy();
    if !reveal {
        return open_url(&p);
    }
    // ponytail: Finder reveal on Mac; elsewhere open the Downloads folder.
    #[cfg(target_os = "macos")]
    return std::process::Command::new("open").args(["-R", &p]).spawn().map(|_| ()).map_err(err);
    #[cfg(not(target_os = "macos"))]
    open_url(&path.parent().unwrap_or(path).to_string_lossy())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = Arc::new(Mutex::new(store::open(dir.join("mail.db").to_str().unwrap())?));
            let syncing = Arc::new(Mutex::new(()));

            // Check for new mail every 2 minutes. ponytail: polling; IMAP IDLE push when it matters.
            let (d, l, handle) = (db.clone(), syncing.clone(), app.handle().clone());
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(120));
                let r = sync_now(&handle, &d, &l);
                handle.emit("synced", r).ok();
            });

            app.manage(App { db, syncing });

            #[cfg(target_os = "macos")]
            {
                use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                let w = app.get_webview_window("main").unwrap();
                apply_vibrancy(&w, NSVisualEffectMaterial::Sidebar, None, None).ok();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_accounts, add_account, add_outlook, remove_account, sync, list_messages, open_message, archive, send, save_draft, list_drafts,
            delete_draft, draft_files, message_files, save_attachment, set_sender_box, sender_rules, forget_sender, snooze, rename_account, list_folders, sync_folder, create_folder, move_message, list_filters, add_filter, delete_filter, open_link,
            conversation, unsubscribe, list_people, save_contact, remove_contact
        ])
        .run(tauri::generate_context!())
        .expect("Inlet failed to start");
}

#[cfg(test)]
mod tests {
    use super::{clean_link, free_path, pct, render, reply_all_cc};

    #[test]
    fn links_lose_their_click_tracking() {
        assert_eq!(clean_link("https://shop.com/item?id=7&utm_source=mail&utm_campaign=x&fbclid=abc"), "https://shop.com/item?id=7");
        assert_eq!(clean_link("https://shop.com/?utm_medium=email"), "https://shop.com/");
        assert_eq!(clean_link("https://www.google.com/url?q=https://site.com/a?utm_source=g&sa=D"), "https://site.com/a");
        assert_eq!(
            clean_link("https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fbank.com%2Flogin&data=05"),
            "https://bank.com/login"
        );
        let verify = "https://app.com/verify?token=abc&redirect=https://app.com/home";
        assert_eq!(clean_link(verify), verify, "a site's own redirect is left alone (it may be a sign-in step)");
        assert_eq!(clean_link("mailto:a@b.com?subject=hi"), "mailto:a@b.com?subject=hi");
        let (page, _, _, n) = render(Some(r#"<a href="https://x.com/p?utm_source=nl&amp;a=1">x</a><a href="https://y.com">y</a>"#), "", false);
        assert_eq!(n, 1);
        assert!(page.contains(r#"href="https://x.com/p?a=1""#), "{page}");
    }

    #[test]
    fn trackers_are_removed_even_with_images_on() {
        let html = r#"<p>Hi</p><img src="https://shop.com/logo.png" width="120"><img src="https://t.shop.com/o.gif" width="1" height="1"><img style="display: none" src="http://x.com/a.png"><img src="https://mailtrack.io/trace/x.png"><img src="data:image/png;base64,AA" width="1">"#;
        let (page, remote, n, _) = render(Some(html), "", true);
        assert_eq!(n, 3, "tiny, hidden and known tracker removed; the logo and the inline image stay");
        assert!(page.contains("logo.png") && page.contains("data:image/png") && !page.contains("o.gif") && !page.contains("mailtrack"));
        assert!(remote);
        let (_, remote, n, _) = render(Some(r#"<p>x</p><img src="https://t.co/p.gif" height="1" width="1">"#), "", false);
        assert_eq!((remote, n), (false, 1), "only a tracker: no 'Load images' nag");
    }

    #[test]
    fn plain_text_quotes_fold() {
        let (page, _, _, _) = render(None, "Sounds good!\n\nOn Mon, Anna wrote:\n> Lunch?", false);
        assert!(page.contains("Sounds good!</pre><div class=\"gmail_quote\">"));
        let (page, _, _, _) = render(None, "> only a quote", false);
        assert!(!page.contains("gmail_quote"), "never fold the whole email");
        assert_eq!(pct("Unsubscribe%20me"), "Unsubscribe me");
    }

    #[test]
    fn reply_all_skips_you_and_duplicates() {
        let cc = reply_all_cc("me@x.com", "anna@x.com", &["Me@x.com, bob@x.com, anna@x.com", "bob@x.com, carl@x.com"]);
        assert_eq!(cc, "bob@x.com, carl@x.com");
        assert_eq!(reply_all_cc("me@x.com", "anna@x.com", &["me@x.com", ""]), "");
    }

    #[test]
    fn saved_files_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("newmail-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.pdf"), b"x").unwrap();
        assert_eq!(free_path(&dir, "a.pdf").file_name().unwrap(), "a (1).pdf");
        assert_eq!(free_path(&dir, "b").file_name().unwrap(), "b");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn email_html_cannot_run_code_and_blocks_trackers() {
        let evil = r#"<p onclick="x()">Hi</p><script>alert(1)</script><img src="https://t.co/photo.jpg"><a href="javascript:x()">a</a><style>p{color:red}</style>"#;
        let (page, remote, _, _) = render(Some(evil), "", false);
        assert!(!page.contains("<script") && !page.contains("onclick") && !page.contains("javascript:"));
        assert!(page.contains("p{color:red}"), "email styles kept");
        assert!(remote, "remote image detected so the UI can offer 'Load images'");
        assert!(page.contains("img-src data: cid:;"), "remote images blocked by default");
        let (page, _, _, _) = render(Some(evil), "", true);
        assert!(page.contains("img-src data: cid: https: http:"));
    }

    #[test]
    fn plain_text_is_escaped() {
        let (page, remote, _, _) = render(None, "<b>not bold</b>", false);
        assert!(page.contains("&lt;b&gt;not bold"));
        assert!(!remote);
    }
}
