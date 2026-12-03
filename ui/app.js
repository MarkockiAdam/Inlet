// Inlet UI. Talks to the Rust engine through Tauri; in a plain browser it runs a demo with made-up mail.

const tauri = window.__TAURI__;
const invoke = tauri ? tauri.core.invoke : demoInvoke;
if (!tauri) {
  document.body.classList.add('demo');
  document.body.insertAdjacentHTML('beforeend', '<div class="demo-badge">Demo · made-up mail · nothing is really sent</div>');
}

const COLORS = { icloud: 'var(--icloud)', gmail: 'var(--gmail)', outlook: 'var(--outlook)', other: 'var(--other)' };
const AV = ['#e07a5f', '#3d5a80', '#81b29a', '#9b5de5', '#f2a541', '#577590', '#c06c84', '#4d908e'];
const HELP = {
  icloud: 'Make an app-specific password: <a href="https://account.apple.com" data-link>account.apple.com</a> → Sign-In and Security → App-Specific Passwords. Paste it below.',
  gmail: 'Turn on 2-Step Verification, then create an app password at <a href="https://myaccount.google.com/apppasswords" data-link>myaccount.google.com/apppasswords</a>. Work accounts may have this turned off by the admin.',
  outlook: `Outlook uses <b>Sign in with Microsoft</b>: you sign in on Microsoft's own page, Inlet never sees your password.<br><br>
    <b>One-time setup</b> (5 min, free): Microsoft wants every mail app to have its own “app ID”.
    <ol style="margin:6px 0 0;padding-left:18px">
      <li>Open <a href="https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade" data-link>Microsoft Entra → App registrations</a> and sign in with your Outlook account.</li>
      <li><b>New registration</b>. Name: Inlet. Account types: <i>“Any Entra ID tenant + personal Microsoft accounts”</i>.</li>
      <li>Redirect URI: choose <b>Public client/native (mobile & desktop)</b>, type <code>http://localhost</code>. Click Register.</li>
      <li>Copy the <b>Application (client) ID</b> and paste it above.</li>
    </ol>`,
  other: 'Use the IMAP server and password your provider gives you (port 993, SSL).',
};

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
const size = (n) => (n < 1024 ? `${n} B` : n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`);
const CLIP = '<svg class="ico" viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="m13 7.5-5.3 5.3a3.2 3.2 0 0 1-4.5-4.5l5.6-5.6a2.1 2.1 0 0 1 3 3L6.2 11.3a1 1 0 0 1-1.5-1.5L10 4.5"/></svg>';
const initials = (s) => (s || '?').replace(/[^\p{L}\p{N} ]/gu, ' ').trim().split(/\s+/).map((w) => w[0]).slice(0, 2).join('').toUpperCase() || '?';
const avColor = (s) => AV[[...(s || '')].reduce((a, c) => a + c.charCodeAt(0), 0) % AV.length];

// box = the view: 'needs' | 'other' (inbox) | 'sent' | 'drafts'
let state = { folders: [], box: 'needs', account: null, q: '', rows: [], sel: 0, open: null, accounts: [], provider: 'icloud', loadImages: false };
let pending = new Map(); // archived in the UI, sent to the server after the undo window
let undoAction = null; // what Z and the Undo button reverse: the latest archive, snooze or send
let toastTimer, lastSync = null, syncErrors = [];

// ---------- Dates ----------
function dayLabel(ts) {
  const d = new Date(ts * 1000), now = new Date();
  const start = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((start(now) - start(d)) / 86400000);
  if (diff <= 0) return 'Today';
  if (diff === 1) return 'Yesterday';
  if (diff < 7) return 'This week';
  return d.toLocaleDateString(undefined, { month: 'long', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
}
// When snoozed mail comes back: "Today 17:30", "Tomorrow 08:00", "Mon 08:00", "12 Jan 08:00".
function wakeLabel(ts) {
  const d = new Date(ts * 1000), now = new Date();
  const days = Math.round((new Date(d.getFullYear(), d.getMonth(), d.getDate()) - new Date(now.getFullYear(), now.getMonth(), now.getDate())) / 86400000);
  const t = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  const day = days === 0 ? 'Today' : days === 1 ? 'Tomorrow' : days < 7 ? d.toLocaleDateString(undefined, { weekday: 'short' })
    : d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  return `${day} ${t}`;
}
function timeLabel(ts) {
  const d = new Date(ts * 1000), label = dayLabel(ts);
  if (label === 'Today') return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (label === 'Yesterday' || label === 'This week') return d.toLocaleDateString(undefined, { weekday: 'short' });
  return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
}

// ---------- Loading ----------
const acctName = (id) => { const a = state.accounts.find((x) => x.id === id); return a ? a.label || a.email : ''; };
// Server folder names are "modified UTF-7": "Dzie&AUI-o" is "Dzieło". Decoded for the screen; the raw name talks to the server.
const fname = (raw) => raw.replace(/&([^-]*)-/g, (_, b) => {
  if (!b) return '&';
  const bin = atob(b.replace(/,/g, '/'));
  let out = '';
  for (let i = 0; i + 1 < bin.length; i += 2) out += String.fromCharCode((bin.charCodeAt(i) << 8) | bin.charCodeAt(i + 1));
  return out;
});
const FOLDER = '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M2 4.5a1 1 0 0 1 1-1h3.2l1.5 1.5H13a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z"/></svg>';

async function loadAccounts() {
  [state.accounts, state.folders] = await Promise.all([invoke('list_accounts'), invoke('list_folders')]);
  $('accounts').innerHTML = state.accounts.map((a, i) => `
    <button data-id="${a.id}" class="${state.account === a.id ? 'on' : ''}" title="${esc(a.email)}">
      <span class="dot" style="background:${COLORS[a.provider] || COLORS.other}"></span>
      <span class="label">${esc(a.label || a.email)}</span>${i < 9 ? `<kbd>⌘${i + 1}</kbd>` : ''}
    </button>`).join('');
  // Your folders, under the inbox they belong to (account names only when there's more than one).
  const many = state.accounts.length > 1;
  $('foldersWrap').hidden = !state.folders.length;
  $('folders').innerHTML = state.accounts.map((a) => {
    const fs = state.folders.filter((f) => f.account_id === a.id);
    if (!fs.length) return '';
    return (many ? `<div class="sub">${esc(a.label || a.email)}</div>` : '') + fs.map((f) => `
      <button data-folder="${esc(f.name)}" data-acct="${a.id}" title="${esc(fname(f.name))}">${FOLDER}<span class="label">${esc(fname(f.name))}</span></button>`).join('');
  }).join('');
  chrome();
}

const inboxView = () => state.box === 'needs' || state.box === 'other';

function chrome() {
  const acct = state.accounts.find((a) => a.id === state.account);
  const where = { sent: 'Sent', drafts: 'Drafts', snoozed: 'Snoozed', settings: 'Settings' }[state.box];
  const name = acct && (acct.label || acct.email);
  $('title').textContent = folderView() ? fname(folderName()) + (state.accounts.length > 1 ? ` · ${name}` : '')
    : state.box === 'settings' ? where : where ? (acct ? `${where} · ${name}` : where) : acct ? name : 'All inboxes';
  document.querySelectorAll('#folders [data-folder]').forEach((b) => b.classList.toggle('on', folderView() && b.dataset.folder === folderName() && +b.dataset.acct === state.account));
  $('allBtn').classList.toggle('on', state.account === null && inboxView());
  document.querySelectorAll('[data-view]').forEach((b) => b.classList.toggle('on', b.dataset.view === state.box));
  $('settingsBtn').classList.toggle('on', state.box === 'settings');
  $('writeBtn').hidden = state.box === 'settings';
  document.querySelectorAll('#accounts [data-id]').forEach((b) => b.classList.toggle('on', +b.dataset.id === state.account && inboxView()));
  $('chips').hidden = !inboxView() || !!state.q || !!state.open; // filters belong to the list, not to an open email
}

async function load() {
  if (state.box === 'settings') return renderSettings();
  try {
    const drafts = state.box === 'drafts' && !state.q;
    const res = await invoke('list_messages', { mailbox: drafts ? 'needs' : state.box, account: state.account, query: state.q });
    state.rows = drafts
      ? (await invoke('list_drafts', { account: state.account })).map((d) => ({
          ...d, draft: true, date: d.updated, seen: true, preview: d.body,
          provider: state.accounts.find((a) => a.id === d.account_id)?.provider,
        }))
      : res.rows.filter((r) => !pending.has(r.id));
    const hidden = drafts ? 0 : res.rows.length - state.rows.length;
    const c = res.counts;
    $('needsN').textContent = Math.max(0, c.needs - (state.box === 'needs' ? hidden : 0));
    $('otherN').textContent = Math.max(0, c.other - (state.box === 'other' ? hidden : 0));
    $('draftsN').textContent = c.drafts || '';
    $('snoozedN').textContent = c.snoozed || '';
  } catch (e) {
    toast(String(e));
  }
  render();
}

// ---------- Rendering ----------
function render() {
  document.querySelectorAll('.chip').forEach((c) => c.classList.toggle('on', c.dataset.box === state.box));
  chrome();
  $('settings').hidden = state.box !== 'settings';
  if (state.box === 'settings') { showSky(null); $('list').hidden = $('read').hidden = true; return; }
  const noAccounts = !state.accounts.length;
  const allClear = !noAccounts && state.box === 'needs' && !state.q && !state.rows.length && !state.open && lastSync;
  showSky(noAccounts ? 'welcome' : allClear ? 'clear' : null);

  $('list').hidden = !!state.open;
  $('read').hidden = !state.open;
  $('panel').classList.toggle('scrolled', !!(state.open ? $('read') : $('list')).scrollTop);
  if (state.open) return;

  state.sel = Math.max(0, Math.min(state.sel, state.rows.length - 1));
  let html = '', day = '';
  state.rows.forEach((m, i) => {
    const at = Math.max(m.date, Math.abs(m.snooze_until || 0)); // mail back from snooze or a reminder counts from when it came back
    const label = dayLabel(at);
    if (label !== day && state.box !== 'snoozed') { day = label; html += `<div class="day">${label}</div>`; }
    // Sent mail and drafts show who it's going to, not who it's from (that's you).
    const outgoing = m.draft || m.kind === 'sent';
    const firstTo = (m.to_addr || '').split(',')[0].trim();
    const who = outgoing ? (firstTo ? `To: ${firstTo}` : 'No recipient yet') : m.from_name;
    const whoAddr = outgoing ? firstTo : m.from_addr;
    const nudge = m.kind === 'sent' && m.snooze_until !== 0 && !state.q && state.box !== 'sent';
    const tag = m.draft ? (m.send_at ? `<span class="nudge-tag wait">Sends ${wakeLabel(m.send_at)}</span>` : '<span class="draft-tag">Draft</span>')
      : nudge ? (m.snooze_until < 0 ? '<span class="nudge-tag">No reply yet</span>' : '<span class="nudge-tag wait">Waiting for a reply</span>')
      : state.q && m.kind === 'sent' ? '<span class="other-tag">· Sent</span>'
      : state.q && m.box === 'other' ? '<span class="other-tag">· Other</span>' : '';
    html += `<div class="row ${i === state.sel ? 'sel' : ''} ${m.seen ? '' : 'unread'}" data-i="${i}">
      <div class="av" style="background:${avColor(whoAddr)}">${esc(initials(outgoing ? firstTo : m.from_name))}<span class="acct" style="background:${COLORS[m.provider] || COLORS.other}"></span></div>
      <div class="from" title="${esc(whoAddr)}">${esc(who)}${m.count > 1 ? `<span class="count" title="${m.count} emails in this conversation">${m.count}</span>` : ''}</div>
      <div class="txt">${tag}${m.has_files ? `<span class="clip" title="Has attachments">${CLIP}</span>` : ''}<b>${esc(m.subject || '(no subject)')}</b>${esc(m.preview)}</div>
      <div class="t">${state.box === 'snoozed' && !state.q ? wakeLabel(m.snooze_until) : timeLabel(at)}</div></div>`;
  });
  if (!state.rows.length) {
    html = state.q ? `<div class="empty">No mail matches “${esc(state.q)}”.</div>`
      : state.box === 'drafts' ? `<div class="empty">No drafts. Anything you start writing is saved here automatically.</div>`
      : state.box === 'snoozed' ? `<div class="empty">Nothing snoozed. Press H on an email to bring it back later.</div>`
      : folderView() && folderSyncing ? `<div class="empty">Opening ${esc(fname(folderName()))}…</div>`
      : folderView() ? `<div class="empty">This folder is empty.</div>`
      : !lastSync ? `<div class="empty">Checking your mail…</div>`
      : `<div class="empty">Nothing here.</div>`;
  }
  $('list').innerHTML = html;
  $('list').querySelector('.row.sel')?.scrollIntoView({ block: 'nearest' });
}

async function openMessage(row) {
  state.open = row;
  row.seen = true;
  $('read').innerHTML = `<div class="empty">Opening…</div>`;
  $('read').scrollTop = 0;
  render();
  try {
    const m = await invoke('open_message', { id: row.id, loadImages: state.loadImages });
    if (state.open !== row) return;
    const inboxMail = !m.sent;
    const reminder = m.sent && row.snooze_until < 0; // sent mail nobody answered, back in Needs you
    $('read').innerHTML = `
      <div class="bar">
        <button class="round" id="back" title="Back · esc" aria-label="Back">${ICON.back}</button>
        <div class="sp"></div>
        <div class="tools">
          ${tool('replyBtn', 'Reply', 'R', ICON.reply)}
          ${m.reply_all_cc ? tool('replyAllBtn', 'Reply all', 'A', ICON.replyAll) : ''}
          ${tool('fwdBtn', 'Forward', 'F', ICON.forward)}
          ${inboxMail && aiReady() ? tool('aiBtn', 'Draft reply', 'D', ICON.spark) : ''}
          ${inboxMail ? `<i class="sep"></i>${tool('moveBtn', 'Move', 'M', ICON.move)}
          ${row.kind === 'inbox' ? tool('snoozeBtn', 'Snooze', 'H', ICON.snooze) : ''}` : ''}
        </div>
        ${inboxMail ? `<button class="done" id="archiveBtn" title="Archive · E">${ICON.archive}<span class="lbl">Archive</span></button>`
          : reminder ? `<button class="done" id="doneBtn" title="Stop reminding me · E">${ICON.check}<span class="lbl">Done</span></button>` : ''}
      </div>
      <h2>${esc(m.subject)}</h2>
      <div class="thread" id="thread"></div>
      <div class="meta">
        <div class="av" style="background:${avColor(m.from_addr)}">${esc(initials(m.from_name))}<span class="acct" style="background:${COLORS[row.provider] || COLORS.other}"></span></div>
        <div class="who">
          <div class="name"><b>${esc(m.from_name)}</b><span class="addr">${esc(m.from_addr)}</span>${!m.sent && !m.unsubscribe
            ? `<button class="contact ${m.saved_contact ? 'on' : ''}" id="contactBtn" title="${m.saved_contact ? 'In your contacts. Rename or remove them in Settings' : 'Save to contacts, so typing their name finds them'}">${m.saved_contact ? `${ICON.check}Contact` : `${ICON.personAdd}Save contact`}</button>` : ''}</div>
          <div class="to" title="${esc([m.to_addr, m.cc_addr].filter(Boolean).join(', '))}">to ${esc(m.to_addr || 'you')}${m.cc_addr ? ` · cc ${esc(m.cc_addr)}` : ''}</div>
        </div>
        <div class="when">${when(m)}${m.unsubscribe ? `<button class="unsub" id="unsubBtn" title="Stop getting these emails">Unsubscribe</button>` : ''}</div>
      </div>
      ${m.files.length ? `<div class="files">${m.files.map((f, i) => `
        <button class="file" data-file="${i}" title="Save ${esc(f.name)} to Downloads">${CLIP}<span class="n">${esc(f.name)}</span><span class="s">${size(f.size)}</span></button>`).join('')}</div>` : ''}
      ${privacyLine(m)}
      ${paper(m)}`;
    mountFrame($('read').querySelector('.paper iframe'), m.html);
    loadThread(row);
    $('back').onclick = closeMessage;
    $('replyBtn').onclick = () => reply(false);
    $('replyAllBtn') && ($('replyAllBtn').onclick = () => reply(false, true));
    $('fwdBtn').onclick = () => forward(false);
    $('aiBtn') && ($('aiBtn').onclick = () => openAiMenu(false));
    $('read').querySelectorAll('[data-file]').forEach((b) => (b.onclick = () => saveFile(row, +b.dataset.file, m.files[+b.dataset.file].name)));
    state.opened = m;
    if (inboxMail) {
      $('archiveBtn').onclick = archive;
      $('snoozeBtn') && ($('snoozeBtn').onclick = () => openSnooze(false));
      $('moveBtn').onclick = () => openMove(false);
    }
    $('doneBtn') && ($('doneBtn').onclick = archive);
    $('unsubBtn') && ($('unsubBtn').onclick = () => unsubscribe(row, m));
    $('contactBtn') && ($('contactBtn').onclick = () => (m.saved_contact ? openSettings() : saveContact(m)));
    $('imgBtn') && ($('imgBtn').onclick = () => { state.loadImages = true; openMessage(row); });
  } catch (e) {
    $('read').innerHTML = `<div class="bar"><button class="btn" id="back" title="Back (esc)">← <span class="lbl">Back</span> <kbd>esc</kbd></button></div><div class="empty">${esc(e)}</div>`;
    $('back').onclick = closeMessage;
  }
}

const paper = (m) => `<div class="paper ${m.plain ? 'plain' : 'html'}"><iframe sandbox="allow-same-origin" referrerpolicy="no-referrer" title="Email"></iframe></div>`;

// Show an email's cleaned HTML: sized to fit, links open in the browser, quoted history folded.
function mountFrame(frame, html) {
  frame.addEventListener('load', () => {
    const doc = frame.contentDocument;
    if (!doc) return;
    doc.documentElement.style.overflow = 'hidden';
    const fit = () => { frame.style.height = doc.body.scrollHeight + 8 + 'px'; };
    foldQuotes(doc);
    fit();
    new ResizeObserver(fit).observe(doc.body);
    doc.addEventListener('click', (e) => {
      const a = e.target.closest('a[href]');
      if (!a) return;
      e.preventDefault();
      openLink(a.getAttribute('href'));
    });
  });
  frame.srcdoc = html;
}

// The earlier emails quoted at the bottom of a reply hide behind •••, like Gmail. Never the whole email.
const QUOTE = '.gmail_quote, blockquote[type="cite"], .yahoo_quoted';
function foldQuotes(doc) {
  const quotes = [...doc.querySelectorAll(QUOTE)].filter((q) => !q.parentElement.closest(QUOTE));
  const len = (el) => el.textContent.replace(/\s+/g, '').length;
  if (!quotes.length || len(doc.body) - quotes.reduce((n, q) => n + len(q), 0) < 1) return;
  const style = doc.createElement('style');
  style.textContent = `.nm-fold{display:none!important}
    .nm-more{all:unset;display:block;width:max-content;margin:10px 0 2px;padding:0 9px;height:16px;border-radius:8px;background:rgba(127,127,127,.16);
      font:700 12px/15px -apple-system,system-ui,sans-serif;letter-spacing:1.5px;opacity:.75;cursor:default}
    .nm-more:hover{opacity:1;background:rgba(127,127,127,.26)}`;
  doc.head.append(style);
  const more = doc.createElement('button');
  more.className = 'nm-more';
  more.textContent = '•••';
  more.title = 'Show the quoted text';
  quotes[0].before(more);
  quotes.forEach((q) => q.classList.add('nm-fold'));
  more.addEventListener('click', () => quotes.forEach((q) => q.classList.toggle('nm-fold')));
}

// Trackers are always removed; remote images wait until you ask.
function privacyLine(m) {
  const hidden = m.has_remote_images && !state.loadImages, links = m.links_cleaned || 0;
  if (!m.trackers && !hidden && !links) return '';
  const parts = [
    m.trackers && `Blocked ${m.trackers === 1 ? 'a tracker' : `${m.trackers} trackers`}`,
    links && `cleaned ${links === 1 ? 'a link' : `${links} links`}`,
    hidden && 'images hidden',
  ].filter(Boolean).join(' · ');
  const text = parts[0].toUpperCase() + parts.slice(1);
  return `<div class="privacy" title="Senders hide tiny images in emails to see when you open them, and add tracking to links to see what you click. Inlet removes both.">
    ${ICON.shield}<span>${text}</span>${hidden ? '<button id="imgBtn">Load images</button>' : ''}</div>`;
}

// The rest of the conversation: one line each, oldest first, above the newest. Unread ones open by themselves.
async function loadThread(row) {
  let rest;
  try { rest = await invoke('conversation', { id: row.id }); } catch { return; }
  if (state.open !== row || !rest.length) return;
  const box = $('thread');
  box.innerHTML = rest.map((r) => {
    const mine = r.kind === 'sent';
    return `<div class="mail"><button class="head">
      <span class="av" style="background:${avColor(r.from_addr)}">${esc(initials(r.from_name))}</span>
      <b>${mine ? 'You' : esc(r.from_name)}</b><span class="pv">${esc(r.preview)}</span><span class="t">${timeLabel(r.date)}</span></button>
      <div class="body" hidden></div></div>`;
  }).join('');
  box.querySelectorAll('.mail').forEach((el, i) => {
    el.querySelector('.head').onclick = () => toggleMail(el, rest[i]);
    if (!rest[i].seen) toggleMail(el, rest[i]);
  });
}

async function toggleMail(el, r) {
  const body = el.querySelector('.body');
  body.hidden = !el.classList.toggle('open');
  if (body.hidden || body.dataset.loaded) return;
  body.dataset.loaded = '1';
  try {
    const x = await invoke('open_message', { id: r.id, loadImages: state.loadImages });
    body.innerHTML = `<div class="to">to ${esc(x.to_addr || 'you')}${x.cc_addr ? ` · cc ${esc(x.cc_addr)}` : ''} · ${when(x)}</div>${paper(x)}`;
    mountFrame(body.querySelector('iframe'), x.html);
  } catch (e) {
    body.innerHTML = `<div class="to">${esc(e)}</div>`;
    delete body.dataset.loaded;
  }
}

async function saveContact(m) {
  try { await invoke('save_contact', { addr: m.from_addr, name: m.from_name === m.from_addr ? '' : m.from_name }); } catch (e) { return toast(String(e)); }
  m.saved_contact = true;
  const b = $('contactBtn');
  if (b) { b.classList.add('on'); b.innerHTML = `${ICON.check}Contact`; b.title = 'In your contacts. Rename or remove them in Settings'; }
  toast(`Saved ${m.from_name} to contacts. Rename them in Settings`);
}

// One-click and email unsubscribes wait 5 s, so Undo works. A web page just opens.
function unsubscribe(row, m) {
  const go = async () => { try { toast(await invoke('unsubscribe', { id: row.id })); } catch (e) { toast(String(e)); } };
  if (m.unsubscribe === 'web') return go();
  const b = $('unsubBtn');
  b.disabled = true;
  b.textContent = 'Unsubscribed';
  const timer = setTimeout(go, 5000);
  undoAction = () => { clearTimeout(timer); if (b.isConnected) { b.disabled = false; b.textContent = 'Unsubscribe'; } };
  toast(`Unsubscribing from ${m.from_name}…`, true);
}

function closeMessage() {
  state.open = null;
  state.opened = null;
  state.loadImages = false;
  load();
}

async function saveFile(row, index, name) {
  toast(`Saving ${name}…`);
  try {
    const saved = await invoke('save_attachment', { id: row.id, index });
    toast(`Saved to Downloads: ${saved}`);
  } catch (e) {
    toast(`Couldn't save: ${e}`);
  }
}

function openLink(url) {
  invoke('open_link', { url }).catch((e) => toast(String(e)));
}

// ---------- Actions ----------
// A row is a conversation: actions take each of its emails.
const each = async (row, f) => { for (const id of row.ids?.length ? row.ids : [row.id]) await f(id); };

function archive() {
  const r = state.open || state.rows[state.sel];
  if (r?.kind === 'sent' && r.snooze_until < 0) return doneReminder(r);
  const row = currentRow();
  if (row) stash(row, `Archived “${row.subject}”`, () => each(row, (id) => invoke('archive', { id })));
}

// "No reply yet" mail: you dealt with it, so it leaves Needs you.
async function doneReminder(row) {
  try { await invoke('snooze', { id: row.id, until: 0 }); } catch (e) { return toast(String(e)); }
  state.rows = state.rows.filter((r) => r !== row);
  state.open = null;
  state.loadImages = false;
  undoAction = async () => { await invoke('snooze', { id: row.id, until: row.snooze_until }); load(); };
  toast('Done. No more reminders for it', true);
  load();
}

function undo() {
  const f = undoAction;
  undoAction = null;
  if (f) { hideToast(); f(); }
}

// ---------- Snooze: hide an email, it comes back on its own ----------
function snoozeTimes() {
  const now = new Date(), at = (d, h) => { const x = new Date(d); x.setHours(h, 0, 0, 0); return x; };
  const tomorrow = at(new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1), 8);
  const monday = at(new Date(now.getFullYear(), now.getMonth(), now.getDate() + ((8 - now.getDay()) % 7 || 7)), 8);
  const later = new Date(now.getTime() + 3 * 3600e3);
  later.setMinutes(later.getMinutes() < 30 ? 0 : 30, 0, 0); // a round time
  const list = [];
  if (later.getDate() === now.getDate()) list.push(['Later today', later]);
  list.push(['Tomorrow morning', tomorrow]);
  if (now.getDay() >= 1 && now.getDay() <= 5) { // weekdays: Saturday 9:00
    list.push(['This weekend', at(new Date(now.getFullYear(), now.getMonth(), now.getDate() + 6 - now.getDay()), 9)]);
  }
  list.push(['Next week', monday]);
  return list;
}

// ---------- One small popover menu, used by Snooze and Move ----------
let menu = null; // { onPick }
function openMenu({ title, items, anchor, fromKeyboard, onPick }) {
  menu = { onPick };
  const m = $('menu');
  m.innerHTML = `<div class="title">${esc(title)}</div>` + items.map(({ label, hint = '', value, cls = '' }, i) =>
    `<button role="menuitem" class="${cls}" data-i="${i}">${esc(label)}<span class="when">${esc(hint)}</span>${i < 9 ? `<kbd>${i + 1}</kbd>` : ''}</button>`).join('');
  menu.items = items;
  // Grow from what opened it: its button, or the selected row.
  const a = (anchor || document.querySelector('.row.sel') || $('title')).getBoundingClientRect(), p = $('panel').getBoundingClientRect();
  m.classList.toggle('instant', fromKeyboard); // keyboard actions never animate
  m.hidden = false;
  m.style.left = Math.max(12, Math.min(a.right - p.left - m.offsetWidth, p.width - m.offsetWidth - 12)) + 'px';
  m.style.top = Math.max(12, Math.min(a.bottom - p.top + 6, p.height - m.offsetHeight - 12)) + 'px';
  m.querySelector('button')?.focus();
}
function closeMenu() { $('menu').hidden = true; menu = null; }
function pickMenu(i) { const m = menu, item = m?.items[i]; if (!item) return; if (!item.keepOpen) closeMenu(); m.onPick(item.value); }
$('menu').addEventListener('click', (e) => { const b = e.target.closest('[data-i]'); if (b) pickMenu(+b.dataset.i); });
$('menu').addEventListener('keydown', (e) => {
  if (e.target.tagName === 'INPUT') { if (e.key === 'Escape') { e.preventDefault(); closeMenu(); } e.stopPropagation(); return; }
  const items = [...$('menu').querySelectorAll('button')], i = items.indexOf(document.activeElement);
  if (e.key === 'Escape') closeMenu();
  else if (/^[1-9]$/.test(e.key)) pickMenu(+e.key - 1);
  else if (e.key === 'ArrowDown' || e.key === 'j') items[(i + 1) % items.length].focus();
  else if (e.key === 'ArrowUp' || e.key === 'k') items[(i - 1 + items.length) % items.length].focus();
  else return;
  e.preventDefault();
  e.stopPropagation();
});
document.addEventListener('mousedown', (e) => { if (menu && !e.target.closest('#menu, #snoozeBtn, #moveBtn, #aiBtn')) closeMenu(); });

const currentRow = () => { const r = state.open || state.rows[state.sel]; return r && !r.draft && r.kind !== 'sent' ? r : null; };

// ---------- Snooze: hide an email, it comes back on its own ----------
function openSnooze(fromKeyboard) {
  const row = currentRow();
  if (!row) return;
  if (row.kind !== 'inbox') return toast('Only inbox mail can be snoozed');
  const items = snoozeTimes().map(([label, d]) => ({ label, hint: wakeLabel(d / 1000), value: Math.floor(d / 1000) }));
  if (row.snooze_until > Date.now() / 1000) items.unshift({ label: 'Back to inbox now', value: 0 });
  openMenu({ title: 'Bring it back…', items, anchor: state.open && $('snoozeBtn'), fromKeyboard, onPick: (until) => snoozeTo(row, until) });
}

async function snoozeTo(row, until) {
  const before = row.snooze_until > Date.now() / 1000 ? row.snooze_until : 0;
  try { await each(row, (id) => invoke('snooze', { id, until })); } catch (e) { return toast(String(e)); }
  state.rows = state.rows.filter((r) => r !== row);
  state.open = null;
  state.loadImages = false;
  undoAction = async () => { await each(row, (id) => invoke('snooze', { id, until: before })); load(); };
  toast(until ? `Snoozed until ${wakeLabel(until)}` : 'Back in your inbox', true);
  load();
}

// ---------- Move: to one of your folders (real server folders), or back to the inbox ----------
const folderView = () => state.box.startsWith('folder:');
const folderName = () => state.box.slice('folder:'.length);

function openMove(fromKeyboard) {
  const row = currentRow();
  if (!row) return;
  const items = [];
  if (row.kind === 'inbox') {
    const other = row.box === 'other';
    items.push({ label: `Always put ${row.from_name || row.from_addr} in ${other ? 'Needs you' : 'Other'}`, value: { sender: other ? 'needs' : 'other' } });
  }
  if (row.kind !== 'inbox') items.push({ label: 'Inbox', value: { folder: 'INBOX', name: 'Inbox' } });
  const here = row.kind.startsWith('folder:') ? row.kind.slice(7) : null;
  state.folders.filter((f) => f.account_id === row.account_id && f.name !== here)
    .forEach((f) => items.push({ label: fname(f.name), value: { folder: f.name, name: fname(f.name) } }));
  items.push({ label: 'New folder…', value: { create: true }, cls: 'new', keepOpen: true });
  openMenu({
    title: 'Move to…', items, anchor: state.open && $('moveBtn'), fromKeyboard,
    onPick: (v) => (v.sender ? moveSender(row, v.sender) : v.create ? newFolderInMenu(row) : moveRow(row, v.folder, v.name)),
  });
}

function newFolderInMenu(row) {
  $('menu').innerHTML = `<div class="title">New folder in ${esc(acctName(row.account_id))}</div>
    <form class="newfolder"><input placeholder="Folder name" autocomplete="off" spellcheck="false"><div class="formerr"></div></form>`;
  const form = $('menu').querySelector('form'), input = form.querySelector('input');
  input.focus();
  form.onsubmit = async (e) => {
    e.preventDefault();
    input.disabled = true;
    try {
      const raw = await invoke('create_folder', { account: row.account_id, name: input.value });
      closeMenu();
      await loadAccounts();
      moveRow(row, raw, fname(raw));
    } catch (err) {
      input.disabled = false;
      form.querySelector('.formerr').textContent = String(err);
      input.focus();
    }
  };
}

// Archive and Move look instant; the server step waits 5 s so Undo is free.
function stash(row, text, commit) {
  const timer = setTimeout(async () => {
    pending.delete(row.id);
    try { await commit(); } catch (e) { toast(String(e)); load(); }
  }, 5000);
  pending.set(row.id, timer);
  state.rows = state.rows.filter((r) => r !== row);
  if (inboxView()) { const n = state.box === 'needs' ? $('needsN') : $('otherN'); n.textContent = Math.max(0, +n.textContent - 1); }
  state.open = null;
  state.loadImages = false;
  undoAction = () => {
    if (!pending.has(row.id)) return; // already done on the server
    clearTimeout(pending.get(row.id));
    pending.delete(row.id);
    load();
  };
  toast(text, true);
  render();
}
function moveRow(row, folder, name) { stash(row, `Moved to ${name}`, () => each(row, (id) => invoke('move_message', { id, folder }))); }

async function moveSender(row, box) {
  await invoke('set_sender_box', { addr: row.from_addr, mailbox: box });
  toast(box === 'other' ? `Mail from ${row.from_name} now goes to Other` : `Mail from ${row.from_name} now goes to Needs you`);
  state.open = null;
  load();
}

let folderSyncing = false;
async function openFolder(account, name) {
  state.box = `folder:${name}`; state.account = account; state.sel = 0; state.open = null;
  loadAccounts();
  await load();
  syncFolder();
}
async function syncFolder() {
  if (!folderView()) return;
  const box = state.box, account = state.account;
  folderSyncing = true;
  if (!state.rows.length) render();
  try { await invoke('sync_folder', { account, folder: folderName() }); } catch (e) { toast(String(e)); }
  folderSyncing = false;
  if (state.box === box && state.account === account && !state.open) load();
}

async function sync() {
  if (!state.accounts.length) return;
  syncFolder();
  $('status').classList.add('busy');
  $('statusText').textContent = 'Checking…';
  try {
    const r = await invoke('sync');
    afterSync(r);
  } catch (e) {
    afterSync({ added: 0, errors: [String(e)] });
  }
}

function afterSync(r) {
  loadAccounts(); // folder list may have changed
  lastSync = new Date();
  syncErrors = r.errors || [];
  $('status').classList.remove('busy');
  statusLine();
  if (!state.open) load();
}

function statusLine() {
  if (!state.accounts.length) { $('statusText').textContent = ''; return; }
  if (syncErrors.length) {
    $('statusText').innerHTML = `<span class="err" title="${esc(syncErrors.join('\n'))}">⚠︎ ${esc(syncErrors[0])}</span>`;
    return;
  }
  if (!lastSync) return;
  const mins = Math.floor((Date.now() - lastSync) / 60000);
  $('statusText').textContent = mins < 1 ? 'Up to date' : `Checked ${mins} min ago`;
}
setInterval(statusLine, 30000);

// ---------- Write and reply ----------
let compose = null; // { replyToId, draftId, initial, timer, files: [{name, mime, data, size}], filesDirty }
const MAX_FILES = 20 * 1024 * 1024;

const composeFields = () => ({
  account: +$('cFrom').value, to: $('cTo').value, cc: $('cCc').value, subject: $('cSubject').value, body: $('cBody').value,
});

const note = (text) => { $('cErr').textContent = $('cErr').title = text; $('cErr').classList.toggle('note', !!text); };

function openCompose({ account, to = '', cc = '', subject = '', body = '', replyToId = null, draftId = null }, fromKeyboard = false) {
  if (!state.accounts.length) return openSettings(true);
  compose = { replyToId, draftId, files: [], filesDirty: false };
  renderFiles();
  $('cFrom').innerHTML = state.accounts.map((a) => `<option value="${a.id}">${esc(a.email)}</option>`).join('');
  $('cFrom').value = account ?? state.account ?? state.accounts[0].id;
  $('cFrom').disabled = !!replyToId; // a reply goes out from the account it came to
  $('cTo').value = to;
  $('cCc').value = cc;
  $('cSubject').value = subject;
  $('cBody').value = body;
  note('');
  $('cDelete').hidden = !draftId;
  setRemind('');
  setWhen('');
  hideSuggest();
  loadPeople();
  compose.initial = JSON.stringify(composeFields());
  $('composeForm').classList.toggle('instant', fromKeyboard); // keyboard actions never animate
  $('composeScrim').hidden = false;
  const focus = to ? $('cBody') : $('cTo');
  focus.focus();
  if (focus === $('cBody')) { focus.setSelectionRange(0, 0); focus.scrollTop = 0; }
}

// "Today, 11:35" · "Yesterday, 09:10" · "Mon 3 Dec, 14:20" · "3 Dec 2025, 14:20"
const when = (m) => {
  const d = new Date(m.date * 1000), label = dayLabel(m.date), now = new Date();
  const t = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (label === 'Today' || label === 'Yesterday') return `${label}, ${t}`;
  const day = d.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
  return `${day}, ${t}`;
};

// Toolbar of an open email: quiet icon + label tools; the shortcut lives in the tooltip.
const I = (d) => `<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${d}</svg>`;
const ICON = {
  back: I('<path d="M9.5 3.5 5 8l4.5 4.5"/>'),
  reply: I('<path d="M6.5 4 3 7.5 6.5 11"/><path d="M3 7.5h6.5A3.5 3.5 0 0 1 13 11v1"/>'),
  replyAll: I('<path d="M8.5 4 5 7.5 8.5 11"/><path d="M5 4 1.5 7.5 5 11"/><path d="M5 7.5h5.5A3.5 3.5 0 0 1 14 11v1"/>'),
  forward: I('<path d="M9.5 4 13 7.5 9.5 11"/><path d="M13 7.5H6.5A3.5 3.5 0 0 0 3 11v1"/>'),
  move: I('<path d="M2 4.5a1 1 0 0 1 1-1h3.2l1.5 1.5H13a1 1 0 0 1 1 1V12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1z"/><path d="M6.5 9h3.5M8.7 7.5 10.2 9l-1.5 1.5"/>'),
  snooze: I('<circle cx="8" cy="8.5" r="5.5"/><path d="M8 5.8v2.9l1.9 1.3"/>'),
  check: I('<path d="m3.5 8.5 3 3 6-7"/>'),
  personAdd: I('<circle cx="6.5" cy="5.5" r="2.5"/><path d="M2 13.5c.6-2.4 2.3-3.7 4.5-3.7s3.9 1.3 4.5 3.7M12.5 5v4M10.5 7h4"/>'),
  shield: I('<path d="M8 1.8 3 3.6v4.1c0 3.1 2.1 5.4 5 6.5 2.9-1.1 5-3.4 5-6.5V3.6z"/><path d="m5.9 8 1.5 1.5L10.3 6.6"/>'),
  spark: I('<path d="M7 2.5 8.2 6 11.5 7.2 8.2 8.4 7 12 5.8 8.4 2.5 7.2 5.8 6z"/><path d="M12.3 10.5v3M10.8 12h3"/>'),
  archive: I('<rect x="2" y="3" width="12" height="3.2" rx="0.8"/><path d="M3 6.2V12a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V6.2M6.5 9h3"/>'),
};
const tool = (id, label, key, icon) => `<button class="tool" id="${id}" title="${label} · ${key}">${icon}<span class="lbl">${label}</span></button>`;

function reply(fromKeyboard, all = false) {
  const row = state.open, m = state.opened;
  if (!row || !m) return;
  const subject = /^re:/i.test(m.subject) ? m.subject : `Re: ${m.subject}`;
  const quoted = (m.text || '').trim().split('\n').map((l) => '> ' + l).join('\n');
  openCompose({
    account: m.account_id, to: m.reply_addr, cc: all ? m.reply_all_cc : '', subject,
    body: `\n\nOn ${when(m)}, ${m.from_name} wrote:\n${quoted}`, replyToId: row.id,
  }, fromKeyboard);
}

// Forward: a new email with the original text below and its attachments included.
async function forward(fromKeyboard) {
  const row = state.open, m = state.opened;
  if (!row || !m) return;
  const subject = /^fwd?:/i.test(m.subject) ? m.subject : `Fwd: ${m.subject}`;
  const head = `---------- Forwarded message ----------\nFrom: ${m.from_name} <${m.from_addr}>\nDate: ${when(m)}\nSubject: ${m.subject}\nTo: ${m.to_addr}`;
  openCompose({ account: m.account_id, subject, body: `\n\n${head}\n\n${(m.text || '').trim()}` }, fromKeyboard);
  if (!m.files.length) return;
  const c = compose;
  $('cErr').textContent = 'Adding attachments…';
  try {
    const files = await invoke('message_files', { id: row.id });
    if (compose !== c) return; // closed meanwhile
    addFiles(files.map((f) => ({ ...f, size: Math.floor((f.data.length * 3) / 4) })));
    $('cErr').textContent = '';
  } catch (e) {
    if (compose === c) $('cErr').textContent = `Couldn't add the attachments: ${e}`;
  }
}

// ---------- Attachments in compose ----------
function renderFiles() {
  const files = compose?.files || [];
  $('cFiles').hidden = !files.length;
  $('cFiles').innerHTML = files.map((f, i) => `
    <span class="file">${CLIP}<span class="n" title="${esc(f.name)}">${esc(f.name)}</span><span class="s">${size(f.size)}</span>
    <button type="button" class="x" data-drop="${i}" title="Remove">×</button></span>`).join('');
}

function addFiles(files) {
  if (!compose || !files.length) return;
  const total = [...compose.files, ...files].reduce((n, f) => n + f.size, 0);
  if (total > MAX_FILES) { $('cErr').textContent = 'Attachments over 20 MB won\'t go through most mail servers. Try fewer or smaller files.'; return; }
  compose.files.push(...files);
  compose.filesDirty = true;
  renderFiles();
  saveDraft();
}

// Read files picked or dropped from Finder as base64 text for the engine.
function readFiles(list) {
  return Promise.all([...list].map((file) => new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve({ name: file.name, mime: file.type || 'application/octet-stream', data: String(r.result).split(',')[1] || '', size: file.size });
    r.onerror = () => reject(`Couldn't read ${file.name}`);
    r.readAsDataURL(file);
  })));
}

$('cAttach').onclick = () => $('cFileInput').click();
$('cFileInput').addEventListener('change', async (e) => {
  try { addFiles(await readFiles(e.target.files)); } catch (err) { $('cErr').textContent = String(err); }
  e.target.value = '';
});
$('cFiles').addEventListener('click', (e) => {
  const i = e.target.dataset?.drop;
  if (i === undefined || !compose) return;
  compose.files.splice(+i, 1);
  compose.filesDirty = true;
  renderFiles();
  saveDraft();
});
const form = $('composeForm');
form.addEventListener('dragover', (e) => { if (e.dataTransfer.types.includes('Files')) { e.preventDefault(); form.classList.add('dropping'); } });
form.addEventListener('dragleave', (e) => { if (!form.contains(e.relatedTarget)) form.classList.remove('dropping'); });
form.addEventListener('drop', async (e) => {
  if (!e.dataTransfer.files.length) return;
  e.preventDefault();
  form.classList.remove('dropping');
  try { addFiles(await readFiles(e.dataTransfer.files)); } catch (err) { $('cErr').textContent = String(err); }
});

function changed() {
  return compose && (compose.filesDirty || JSON.stringify(composeFields()) !== compose.initial);
}

// Drafts save themselves while you type, so closing never loses anything.
async function saveDraft() {
  if (!compose || (!changed() && !compose.draftId)) return;
  clearTimeout(compose.timer);
  const c = compose;
  try {
    // Files only go along when they changed, so typing stays light even with big attachments.
    const files = c.filesDirty ? c.files.map(({ name, mime, data }) => ({ name, mime, data })) : null;
    c.saved = true;
    c.draftId = await invoke('save_draft', { id: c.draftId, ...composeFields(), replyToId: c.replyToId, files });
    if (files) c.filesDirty = false;
    $('cDelete').hidden = false;
  } catch (e) {
    $('cErr').textContent = `Couldn't save draft: ${e}`;
  }
}

async function closeCompose() {
  if (!compose) return;
  const c = compose, hadChanges = changed() || c.saved;
  if (hadChanges || c.draftId) await saveDraft();
  // A scheduled draft opened for a look stays scheduled (for the time the picker shows now).
  const sendAt = c.scheduled && c.draftId && sendLaterTime($('cWhen').value);
  if (sendAt > Date.now() / 1000) await invoke('schedule_draft', { id: c.draftId, sendAt, remindAt: remindTime($('cRemind').value, sendAt) });
  $('composeScrim').hidden = true;
  compose = null;
  if (sendAt > Date.now() / 1000) toast(`Still scheduled · ${wakeLabel(sendAt)}`);
  else if (hadChanges || c.scheduled) toast('Saved to Drafts');
  load();
}

async function deleteDraft() {
  if (compose?.draftId) await invoke('delete_draft', { id: compose.draftId });
  clearTimeout(compose?.timer);
  $('composeScrim').hidden = true;
  compose = null;
  toast('Draft deleted');
  load();
}

$('composeForm').addEventListener('input', () => {
  if (!compose) return;
  clearTimeout(compose.timer);
  compose.timer = setTimeout(saveDraft, 700);
});
$('cDelete').onclick = deleteDraft;

async function openDraft(d) {
  openCompose({ account: d.account_id, to: d.to_addr, cc: d.cc_addr, subject: d.subject, body: d.body, replyToId: d.reply_to_id, draftId: d.id });
  if (d.send_at) {
    // Off the schedule while you look at it, so it can't go out mid-edit. Closing puts it back.
    compose.scheduled = true;
    invoke('schedule_draft', { id: d.id, sendAt: null, remindAt: null });
    setWhen('pick', d.send_at);
    const days = d.remind_at ? Math.round((d.remind_at - d.send_at) / 86400) : 0;
    setRemind(['1', '3', '7'].includes(String(days)) ? String(days) : '');
  }
  if (!d.has_files) return;
  const c = compose;
  const files = await invoke('draft_files', { id: d.id });
  if (compose !== c) return;
  c.files = files.map((f) => ({ ...f, size: Math.floor((f.data.length * 3) / 4) }));
  renderFiles();
}

// Send waits 5 seconds so you can take it back. Saved as a draft first, so quitting in between loses nothing.
$('composeForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  if (!compose) return;
  note('');
  if (!/\S/.test($('cTo').value)) { $('cErr').textContent = 'Add at least one person in To.'; return; }
  const sendAt = sendLaterTime($('cWhen').value);
  if ($('cWhen').value && !(sendAt > Date.now() / 1000 + 30)) { $('cErr').textContent = 'Pick a time in the future.'; return; }
  compose.filesDirty ||= !compose.draftId && compose.files.length > 0;
  compose.saved = true;
  if (changed() || !compose.draftId) { compose.initial = ''; await saveDraft(); }
  const c = compose, fields = composeFields();
  c.remind = $('cRemind').value;
  if (sendAt) return schedule(c, sendAt);
  $('composeScrim').hidden = true;
  compose = null;
  const timer = setTimeout(() => sendNow(c, fields), 5000);
  undoAction = () => { clearTimeout(timer); reopenCompose(c, fields); };
  toast('Sending…', true);
  load();
});

// Send later: the draft goes out on its own at that time (Inlet checks every 20 seconds while it runs).
async function schedule(c, sendAt) {
  try {
    await invoke('schedule_draft', { id: c.draftId, sendAt, remindAt: remindTime(c.remind, sendAt) });
  } catch (e) { return ($('cErr').textContent = `Couldn't schedule: ${e}`); }
  $('composeScrim').hidden = true;
  compose = null;
  undoAction = async () => { await invoke('schedule_draft', { id: c.draftId, sendAt: null, remindAt: null }); toast('Not scheduled. It\'s in Drafts'); load(); };
  toast(`Scheduled · ${wakeLabel(sendAt)}`, true);
  load();
}

async function sendNow(c, fields) {
  if (undoAction) hideToast();
  try {
    const files = c.files.map(({ name, mime, data }) => ({ name, mime, data }));
    if (files.length) toast('Sending files…');
    const remindAt = remindTime(c.remind);
    await invoke('send', { ...fields, replyToId: c.replyToId ?? null, draftId: c.draftId ?? null, files, remindAt });
    toast(remindAt ? `Sent ✓ · If nobody replies, it's back ${wakeLabel(remindAt)}` : 'Sent ✓');
    sync(); // brings your sent email into Sent
  } catch (err) {
    reopenCompose(c, fields);
    $('cErr').textContent = `Not sent: ${err}`;
  }
}

function reopenCompose(c, f) {
  if (compose) return toast('Your email is back in Drafts'); // already writing another one
  compose = c;
  $('cFrom').innerHTML = state.accounts.map((a) => `<option value="${a.id}">${esc(a.email)}</option>`).join('');
  $('cFrom').value = f.account;
  $('cFrom').disabled = !!c.replyToId;
  $('cTo').value = f.to; $('cCc').value = f.cc; $('cSubject').value = f.subject; $('cBody').value = f.body;
  note('');
  $('cDelete').hidden = !c.draftId;
  setRemind(c.remind || '');
  setWhen('');
  c.initial = JSON.stringify(composeFields());
  renderFiles();
  $('composeForm').classList.add('instant');
  $('composeScrim').hidden = false;
  $('cBody').focus();
}
// ---------- Names in To and Cc: type "anna" and pick Anna Kowalska <anna@x.com>, like Gmail ----------
let people = [], sugg = null; // sugg: { input, items, i }
const loadPeople = async () => { try { people = await invoke('list_people'); } catch { people = []; } };
const fold = (s) => (s || '').normalize('NFD').replace(/\p{M}/gu, '').replace(/ł/g, 'l').replace(/Ł/g, 'L').toLowerCase();
const lastPart = (v) => v.slice(Math.max(v.lastIndexOf(','), v.lastIndexOf(';')) + 1);

function suggest(input) {
  const t = fold(lastPart(input.value).trim());
  if (!t || t.includes('<')) return hideSuggest();
  const have = input.value.toLowerCase();
  const items = people.filter((p) => !have.includes(p.addr) && (fold(p.addr).startsWith(t) || fold(p.name).startsWith(t)
    || fold(p.name).split(/\s+/).some((w) => w.startsWith(t)))).slice(0, 6);
  if (!items.length) return hideSuggest();
  sugg = { input, items, i: 0 };
  const box = $('suggest'), line = input.closest('.line');
  box.innerHTML = items.map((p, i) => `<div class="opt ${i ? '' : 'sel'}" data-i="${i}">
    <span class="av" style="background:${avColor(p.addr)}">${esc(initials(p.name || p.addr))}</span>
    <b>${esc(p.name || p.addr)}</b>${p.name ? `<span>${esc(p.addr)}</span>` : ''}</div>`).join('');
  box.style.top = line.offsetTop + line.offsetHeight - 4 + 'px';
  box.style.left = input.offsetLeft - 8 + 'px';
  box.hidden = false;
}
function hideSuggest() { $('suggest').hidden = true; sugg = null; }
function pickSuggest(i) {
  const { input, items } = sugg, p = items[i];
  const name = p.name.replace(/[",;<>]/g, '').trim();
  const before = input.value.slice(0, input.value.length - lastPart(input.value).length);
  input.value = `${before}${before && !/\s$/.test(before) ? ' ' : ''}${name ? `${name} <${p.addr}>` : p.addr}, `;
  hideSuggest();
  input.focus();
  input.dispatchEvent(new Event('input', { bubbles: true })); // saves the draft
}
['cTo', 'cCc'].forEach((id) => {
  const input = $(id);
  input.addEventListener('input', (e) => { if (e.isTrusted) suggest(input); });
  input.addEventListener('blur', hideSuggest);
  input.addEventListener('keydown', (e) => {
    if (!sugg || sugg.input !== input || e.metaKey || e.ctrlKey) return;
    const n = sugg.items.length;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') sugg.i = (sugg.i + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
    else if (e.key === 'Enter' || e.key === 'Tab') return e.preventDefault(), pickSuggest(sugg.i);
    else if (e.key === 'Escape') return e.preventDefault(), e.stopPropagation(), hideSuggest();
    else return;
    e.preventDefault();
    $('suggest').querySelectorAll('.opt').forEach((o, i) => o.classList.toggle('sel', i === sugg.i));
  });
});
$('suggest').addEventListener('mousedown', (e) => { // mousedown keeps the focus in the field
  const o = e.target.closest('.opt');
  e.preventDefault();
  if (o && sugg) pickSuggest(+o.dataset.i);
});

// "Remind me if nobody replies": a plain select, days from now, at 9:00.
function setRemind(v) { $('cRemind').value = v; $('cRemind').classList.toggle('on', !!v); }
$('cRemind').onchange = () => setRemind($('cRemind').value);
function remindTime(days, from = Date.now() / 1000) {
  if (!days) return null;
  const d = new Date(from * 1000);
  d.setDate(d.getDate() + +days);
  d.setHours(9, 0, 0, 0);
  return Math.floor(d / 1000);
}

// "Send later": a plain select. The button says Schedule when a time is picked.
const at = (d, h) => { d.setHours(h, 0, 0, 0); return Math.floor(d / 1000); };
function sendLaterTime(v) {
  const d = new Date();
  if (v === 'hour') return Math.floor(Date.now() / 1000 / 300) * 300 + 3600; // a round 5 minutes
  if (v === 'evening') return at(d, 18);
  if (v === 'morning') { d.setDate(d.getDate() + 1); return at(d, 8); }
  if (v === 'monday') { d.setDate(d.getDate() + ((8 - d.getDay()) % 7 || 7)); return at(d, 8); }
  if (v === 'pick') return $('cAt').value ? Math.floor(new Date($('cAt').value) / 1000) : null;
  return null;
}
const localInput = (ts) => new Date(ts * 1000 - new Date(ts * 1000).getTimezoneOffset() * 60000).toISOString().slice(0, 16);
function setWhen(v, pickAt) {
  const sel = $('cWhen');
  for (const o of sel.options) {
    if (!o.dataset.label) o.dataset.label = o.textContent;
    const t = ['hour', 'evening', 'morning', 'monday'].includes(o.value) && sendLaterTime(o.value);
    o.textContent = t ? `${o.dataset.label} · ${new Date(t * 1000).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}` : o.dataset.label;
    o.hidden = o.value === 'evening' && new Date().getHours() >= 17;
  }
  sel.value = v;
  sel.classList.toggle('on', !!v);
  sel.hidden = v === 'pick'; // the time field takes its place; × goes back to Send now
  $('cAtBox').hidden = v !== 'pick';
  if (v === 'pick') {
    $('cAt').min = localInput(Date.now() / 1000);
    $('cAt').value = localInput(pickAt || sendLaterTime('morning'));
  }
  $('cSend').firstChild.textContent = v ? 'Schedule ' : 'Send ';
}
$('cWhen').onchange = () => { setWhen($('cWhen').value); if ($('cWhen').value === 'pick') $('cAt').focus(); };
$('cAtX').onclick = () => { setWhen(''); $('cWhen').focus(); };
$('cClose').onclick = () => closeCompose();
$('composeScrim').addEventListener('keydown', (e) => {
  if (e.key === 'Escape') { e.preventDefault(); closeCompose(); }
  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) { e.preventDefault(); $('composeForm').requestSubmit(); }
});
$('writeBtn').onclick = () => openCompose({});

// ---------- AI reply drafts: your own model, Inlet's guidance ----------
const aiReady = () => !!(state.ai?.url && state.ai?.model);
const loadAi = async () => { try { state.ai = await invoke('ai_settings'); } catch { state.ai = null; } };
const isLocal = (url) => { try { return ['localhost', '127.0.0.1', '[::1]'].includes(new URL(url).hostname); } catch { return true; } };

function openAiMenu(fromKeyboard) {
  const row = state.open, m = state.opened;
  if (!row || !m || m.sent || !aiReady()) return;
  openMenu({ title: '', items: [], anchor: $('aiBtn'), fromKeyboard, onPick() {} });
  $('menu').innerHTML = `<div class="title">Draft a reply with ${esc(state.ai.model)}</div>
    <form class="newfolder"><input placeholder="What should it say? (optional)" autocomplete="off">
    <div class="hint">Enter to write it. You check it before it's sent.</div></form>`;
  const form = $('menu').querySelector('form'), input = form.querySelector('input');
  input.focus();
  form.onsubmit = (e) => { e.preventDefault(); closeMenu(); aiDraft(row, input.value); };
}

// Opens the reply right away; the draft lands on top when the model is done.
async function aiDraft(row, instruction) {
  reply(false);
  const c = compose, quote = $('cBody').value;
  if (!c) return;
  note(`Writing with ${state.ai.model}…`);
  $('cErr').classList.add('busy');
  try {
    const text = await invoke('ai_draft', { id: row.id, instruction });
    if (compose !== c) return;
    if ($('cBody').value !== quote) return note('You started writing, so the AI draft was left out.');
    $('cBody').value = text + quote;
    $('cBody').focus();
    $('cBody').setSelectionRange(0, 0);
    $('cBody').scrollTop = 0;
    note(`Drafted by ${state.ai.model} · read it before sending`);
    saveDraft();
  } catch (e) {
    if (compose === c) { note(''); $('cErr').textContent = `No AI draft: ${e}`; }
  } finally {
    $('cErr').classList.remove('busy');
  }
}

// ---------- Toast ----------
function toast(text, withUndo = false) {
  if (!withUndo) undoAction = null;
  $('toastText').textContent = text;
  $('undo').hidden = !withUndo;
  $('toast').classList.remove('hide');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(hideToast, withUndo ? 5000 : 4000);
}
function hideToast() { $('toast').classList.add('hide'); undoAction = null; }

// ---------- Blue moments (welcome, inbox zero) ----------
let skyMode = null;
function showSky(mode) {
  $('sky').classList.toggle('show', !!mode);
  if (!mode || mode === skyMode) { skyMode = mode; return; }
  skyMode = mode;
  $('skyTitle').textContent = mode === 'welcome' ? 'Welcome to Inlet.' : 'All clear.';
  $('skyText').textContent = mode === 'welcome' ? 'All your email in one calm place. Start with one account.' : 'Nothing needs you right now.';
  $('skyBtn').hidden = mode !== 'welcome';
  drawSky();
}

function drawSky() {
  const c = $('sky').querySelector('canvas'), cell = 4;
  const w = Math.ceil(c.clientWidth / cell) || 200, h = Math.ceil(c.clientHeight / cell) || 150;
  c.width = w; c.height = h;
  const ctx = c.getContext('2d'), img = ctx.createImageData(w, h);
  const B = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]; // Bayer 4x4 ordered dither
  const off = getComputedStyle(document.documentElement).getPropertyValue('--sky-off').split(',').map(Number); // paper color: white, or dark in dark mode
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const wave = Math.sin((x / w) * Math.PI * 1.3 + 0.6) * 0.16 + Math.sin(x / 9) * 0.015;
    const v = Math.max(0, Math.min(1, 1 - (y / h - 0.4 - wave) / 0.4));
    const on = v * 16 > B[(y % 4) * 4 + (x % 4)];
    const k = (y * w + x) * 4;
    img.data[k] = on ? 36 : off[0]; img.data[k + 1] = on ? 87 : off[1]; img.data[k + 2] = on ? 245 : off[2]; img.data[k + 3] = 255;
  }
  ctx.putImageData(img, 0, 0);
}
addEventListener('resize', () => skyMode && drawSky());
matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => skyMode && drawSky());

// ---------- Accounts sheet ----------
function openSheet() {
  $('scrim').hidden = false;
  setProvider(state.provider);
  $('formErr').textContent = '';
  setTimeout(() => $('fEmail').focus(), 50);
}
function closeSheet() { $('scrim').hidden = true; $('fPass').value = ''; }
function setProvider(p) {
  state.provider = p;
  document.querySelectorAll('#providers button').forEach((b) => b.classList.toggle('on', b.dataset.p === p));
  $('help').innerHTML = HELP[p];
  $('hostField').hidden = p !== 'other';
  $('fEmail').placeholder = { icloud: 'you@icloud.com', gmail: 'you@gmail.com', outlook: 'you@outlook.com', other: 'you@example.com' }[p];
  const ms = p === 'outlook';
  $('passField').hidden = ms;
  $('appIdField').hidden = !ms;
  $('fAppId').value ||= localStorage.getItem('msAppId') || '';
  $('addBtn').textContent = ms ? 'Sign in with Microsoft' : 'Add account';
}

$('addForm').addEventListener('submit', async (e) => {
  e.preventDefault();
  $('formErr').textContent = '';
  $('addBtn').disabled = true;
  const ms = state.provider === 'outlook';
  $('addBtn').textContent = ms ? 'Finish signing in in your browser…' : 'Checking…';
  try {
    if (ms) {
      localStorage.setItem('msAppId', $('fAppId').value.trim());
      await invoke('add_outlook', { email: $('fEmail').value, clientId: $('fAppId').value });
    } else {
      await invoke('add_account', { email: $('fEmail').value, password: $('fPass').value, provider: state.provider, host: $('fHost').value || null });
    }
    $('fEmail').value = $('fHost').value = '';
    closeSheet();
    await loadAccounts();
    load();
    sync();
  } catch (err) {
    $('formErr').textContent = String(err);
  } finally {
    $('addBtn').disabled = false;
    $('addBtn').textContent = state.provider === 'outlook' ? 'Sign in with Microsoft' : 'Add account';
  }
});

// ---------- Settings ----------
const PROVIDER = { icloud: 'iCloud', gmail: 'Gmail', outlook: 'Outlook', other: 'IMAP' };

function openSettings(add = false) {
  state.box = 'settings'; state.open = null; state.q = ''; $('q').value = ''; state.rows = [];
  load();
  if (add) openSheet();
}

async function renderSettings() {
  render();
  let rules = [], filters = [], contacts = [];
  try { [rules, filters, contacts] = await Promise.all([invoke('sender_rules'), invoke('list_filters'), invoke('list_people')]); } catch (e) { toast(String(e)); }
  contacts = contacts.filter((p) => p.saved);
  if (state.box !== 'settings') return;
  const many = state.accounts.length > 1;
  const where = (f) => (f.target === 'other' ? 'Other' : f.target === 'needs' ? 'Needs you' : fname(f.target.slice(7)));
  const folderOptions = state.accounts.map((a) => {
    const fs = state.folders.filter((f) => f.account_id === a.id);
    return fs.length ? `<optgroup label="${esc(many ? `Folders in ${a.label || a.email}` : 'Folders')}">${fs.map((f) =>
      `<option value="${esc(JSON.stringify({ account: a.id, target: `folder:${f.name}` }))}">${esc(fname(f.name))}</option>`).join('')}</optgroup>` : '';
  }).join('');
  $('settings').innerHTML = `
    <section>
      <h3>Accounts</h3>
      <div class="group">
        ${state.accounts.map((a) => `<div class="item">
          <span class="dot" style="background:${COLORS[a.provider] || COLORS.other}"></span>
          <span class="e" data-name="${a.id}">${esc(a.label || a.email)}${a.label ? ` <small>${esc(a.email)}</small>` : ''}</span>
          <small>${PROVIDER[a.provider] || 'IMAP'}</small>
          <button data-rename="${a.id}">Rename</button>
          <button class="danger" data-remove="${a.id}">Remove</button></div>`).join('')}
        <button class="item add" data-add>
          <svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" style="color:inherit"><path d="M8 3.5v9M3.5 8h9"/></svg>Add account</button>
      </div>
      <p class="note">Rename an inbox to call it what you like, such as “Work” or “Personal”. Passwords are kept in your Mac's Keychain. Removing an account leaves your mail on the server.</p>
    </section>
    <section>
      <h3>Contacts</h3>
      ${contacts.length ? `<div class="group">${contacts.map((p) => `<div class="item">
          <span class="av" style="background:${avColor(p.addr)}">${esc(initials(p.name || p.addr))}</span>
          <span class="e" data-contact="${esc(p.addr)}">${esc(p.name || p.addr)}${p.name ? ` <small>${esc(p.addr)}</small>` : ''}</span>
          <button data-renamecontact="${esc(p.addr)}" data-current="${esc(p.name)}">Rename</button>
          <button class="danger" data-removecontact="${esc(p.addr)}">Remove</button></div>`).join('')}</div>` : ''}
      <p class="note">${contacts.length ? 'Type a name in To or Cc and Inlet fills in the address. Searching a name finds all your mail with them.'
        : 'Open an email and choose Save contact. Then typing their name in To or Cc fills in the address. People you’ve written to are suggested too.'}</p>
    </section>
    <section>
      <h3>Filters</h3>
      <div class="group">
        ${filters.map((f) => `<div class="item">
          <span class="e">${f.field === 'subject' ? 'Subject' : 'From'} contains “${esc(f.value)}” → <b>${esc(where(f))}</b>${f.account_id && many ? ` <small>${esc(acctName(f.account_id))}</small>` : ''}</span>
          <button class="danger" data-delfilter="${f.id}">Delete</button></div>`).join('')}
        <form class="item filterform" id="filterForm">
          <span>When</span>
          <select name="field"><option value="from">From</option><option value="subject">Subject</option></select>
          <span>contains</span>
          <input name="value" placeholder="amazon" autocomplete="off" spellcheck="false">
          <span>→</span>
          <select name="target">
            <option value='{"target":"other"}'>Other</option>
            <option value='{"target":"needs"}'>Needs you</option>
            ${folderOptions}
          </select>
          <button type="submit" class="go">Add</button>
        </form>
      </div>
      <p class="note">Filters run every time Inlet checks for mail, on everything in your inbox. Moving to a folder happens on the server, so your phone sees it too.${state.folders.length ? '' : ' To make a folder, open an email and choose Move → New folder.'}</p>
      <p class="note err" id="filterErr"></p>
    </section>
    <section>
      <h3>AI replies</h3>
      <form class="group aiform" id="aiForm">
        <label class="item"><span>Server</span><input name="url" value="${esc(state.ai?.url || '')}" placeholder="http://localhost:11434/v1" autocomplete="off" spellcheck="false"></label>
        <label class="item"><span>Model</span><input name="model" list="aiModels" value="${esc(state.ai?.model || '')}" placeholder="llama3.2" autocomplete="off" spellcheck="false">
          <button type="button" id="aiCheck">Find models</button></label>
        <datalist id="aiModels"></datalist>
        <label class="item"><span>About you</span><input name="notes" value="${esc(state.ai?.notes || '')}" placeholder="My name is Adam. I write short, friendly replies." autocomplete="off"></label>
        <div class="item save"><button type="submit" class="go">Save</button></div>
      </form>
      <p class="note">Inlet doesn't come with a model: you bring your own. Run one on your Mac with <a href="https://ollama.com" data-link>Ollama</a> or <a href="https://lmstudio.ai" data-link>LM Studio</a>, then paste its address here. Inlet adds the guidance: same language, your tone, short, and no made-up facts. Open an email and press D.</p>
      ${state.ai?.url && !isLocal(state.ai.url) ? '<p class="note err">This server isn\'t on your Mac. Emails you draft replies to are sent to it.</p>' : ''}
      <p class="note err" id="aiErr"></p>
    </section>
    <section>
      <h3>Sorted senders</h3>
      ${rules.length ? `<div class="group">${rules.map((r) => `<div class="item">
          <span class="e">${esc(r.addr)}</span>
          <span class="box ${r.mailbox}">${r.mailbox === 'needs' ? 'Needs you' : 'Other'}</span>
          <button data-forget="${esc(r.addr)}">Forget</button></div>`).join('')}</div>` : ''}
      <p class="note">${rules.length ? 'Forget a sender and Inlet sorts their mail on its own again.'
        : 'When you move a sender to Needs you or Other, they show up here.'}</p>
    </section>`;
}

$('settings').addEventListener('submit', async (e) => {
  if (e.target.id === 'aiForm') {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(e.target));
    try {
      await invoke('set_ai_settings', { settings: f });
      await loadAi();
      toast(aiReady() ? 'AI replies are on. Open an email and press D' : 'Saved');
      return renderSettings();
    } catch (err) { return ($('aiErr').textContent = String(err)); }
  }
  if (e.target.id !== 'filterForm') return;
  e.preventDefault();
  const f = new FormData(e.target), dest = JSON.parse(f.get('target'));
  try {
    await invoke('add_filter', { field: f.get('field'), value: f.get('value'), account: dest.account ?? null, target: dest.target });
    toast('Filter added. It runs the next time mail is checked.');
    await renderSettings();
    sync();
  } catch (err) { $('filterErr').textContent = String(err); }
});

// Rename an inbox right in the list: Enter saves, Esc cancels.
function startRename(id) {
  const a = state.accounts.find((x) => x.id === id);
  editInline(document.querySelector(`[data-name="${id}"]`), a.label || '', a.email, async (v) => { await invoke('rename_account', { id, label: v }); await loadAccounts(); });
}

function editInline(span, value, placeholder, onSave) {
  span.innerHTML = `<input class="rename" value="${esc(value)}" placeholder="${esc(placeholder)}" autocomplete="off" spellcheck="false">`;
  const input = span.querySelector('input');
  input.focus();
  input.select();
  let done = false;
  const save = async (keep) => {
    if (done) return;
    done = true;
    if (keep) { try { await onSave(input.value); } catch (e) { toast(String(e)); } }
    renderSettings();
  };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); save(true); }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); save(false); }
  });
  input.addEventListener('blur', () => save(true));
}

$('settings').addEventListener('click', async (e) => {
  const link = e.target.closest('a[data-link]');
  if (link) { e.preventDefault(); return openLink(link.href); }
  if (e.target.id === 'aiCheck') {
    const url = $('aiForm').url.value || $('aiForm').url.placeholder;
    $('aiErr').textContent = '';
    e.target.textContent = 'Looking…';
    try {
      const models = await invoke('check_ai', { url });
      $('aiModels').innerHTML = models.map((m) => `<option value="${esc(m)}">`).join('');
      if (!$('aiForm').url.value) $('aiForm').url.value = url;
      if (!$('aiForm').model.value && models[0]) $('aiForm').model.value = models[0];
      $('aiErr').textContent = models.length ? '' : 'The server runs, but has no models yet. In Ollama: ollama pull llama3.2';
      e.target.textContent = models.length ? `${models.length} found ✓` : 'Find models';
      if (models.length) $('aiForm').model.focus();
    } catch (err) { $('aiErr').textContent = String(err); e.target.textContent = 'Find models'; }
    return;
  }
  const b = e.target.closest('button');
  if (!b || b.closest('form')) return; // the filter form has its own submit
  if (b.dataset.rename) return startRename(+b.dataset.rename);
  if (b.dataset.renamecontact) {
    const addr = b.dataset.renamecontact;
    return editInline(document.querySelector(`[data-contact="${CSS.escape(addr)}"]`), b.dataset.current, addr, (name) => invoke('save_contact', { addr, name }));
  }
  if (b.dataset.removecontact) { await invoke('remove_contact', { addr: b.dataset.removecontact }); return renderSettings(); }
  if (b.dataset.delfilter) { await invoke('delete_filter', { id: +b.dataset.delfilter }); return renderSettings(); }
  if ('add' in b.dataset) return openSheet();
  if (b.dataset.forget) {
    await invoke('forget_sender', { addr: b.dataset.forget });
    return renderSettings();
  }
  const id = +b.dataset.remove;
  if (!id) return;
  const a = state.accounts.find((x) => x.id === id);
  if (!confirm(`Remove ${a.email} from Inlet? Your mail stays on the server.`)) return;
  await invoke('remove_account', { id });
  if (state.account === id) state.account = null;
  await loadAccounts();
  renderSettings();
});

// ---------- Events ----------
$('providers').addEventListener('click', (e) => { const b = e.target.closest('button'); if (b) setProvider(b.dataset.p); });
$('cancelBtn').onclick = closeSheet;
$('scrim').addEventListener('click', (e) => { if (e.target === $('scrim')) closeSheet(); });
$('help').addEventListener('click', (e) => { const a = e.target.closest('a[data-link]'); if (a) { e.preventDefault(); openLink(a.href); } });
$('settingsBtn').onclick = () => (state.box === 'settings' ? selectBox('needs') : openSettings());
$('skyBtn').onclick = () => openSettings(true);
$('syncBtn').onclick = sync;
$('undo').onclick = undo;
$('allBtn').onclick = () => { state.box = 'needs'; selectAccount(null); };
document.querySelectorAll('[data-view]').forEach((b) => (b.onclick = () => selectBox(b.dataset.view)));
$('folders').addEventListener('click', (e) => {
  const b = e.target.closest('[data-folder]');
  if (b) openFolder(+b.dataset.acct, b.dataset.folder);
});
$('accounts').addEventListener('click', (e) => {
  const b = e.target.closest('button');
  if (!b) return;
  if (!inboxView()) state.box = 'needs'; // an account click shows its inbox
  selectAccount(+b.dataset.id);
});
document.querySelectorAll('.chip').forEach((c) => (c.onclick = () => selectBox(c.dataset.box)));
$('list').addEventListener('click', (e) => {
  const r = e.target.closest('.row');
  if (!r) return;
  state.sel = +r.dataset.i;
  const row = state.rows[state.sel];
  row.draft ? openDraft(row) : openMessage(row);
});
// A hairline under the header appears only once something scrolls beneath it.
['list', 'read'].forEach((id) => $(id).addEventListener('scroll', (e) => $('panel').classList.toggle('scrolled', e.target.scrollTop > 0), { passive: true }));

let searchTimer;
$('q').addEventListener('input', (e) => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => { state.q = e.target.value.trim(); state.sel = 0; state.open = null; load(); }, 120);
});
$('q').addEventListener('keydown', (e) => {
  if (e.key === 'Escape') { e.target.value = ''; state.q = ''; e.target.blur(); load(); }
  if (e.key === 'Enter' || e.key === 'ArrowDown') { e.preventDefault(); e.target.blur(); }
});

function selectAccount(id) { state.account = id; state.sel = 0; state.open = null; loadAccounts(); load(); }
function selectBox(box) { state.box = box; state.sel = 0; state.open = null; load(); }

document.addEventListener('keydown', (e) => {
  if (!$('scrim').hidden) { if (e.key === 'Escape') closeSheet(); return; }
  if (!$('composeScrim').hidden) return;
  if (menu) return; // the menu handles its own keys
  if (e.target.closest?.('input, textarea, select')) return; // typing is typing, not shortcuts
  const mod = e.metaKey || e.ctrlKey;
  if (mod && /^[0-9]$/.test(e.key)) {
    e.preventDefault();
    const n = +e.key;
    if (n === 0) selectAccount(null);
    else if (state.accounts[n - 1]) selectAccount(state.accounts[n - 1].id);
    return;
  }
  if (mod && e.key === 'r') { e.preventDefault(); sync(); return; }
  if (mod && e.key === ',') { e.preventDefault(); openSettings(); return; }
  if (state.box === 'settings') { if (e.key === 'Escape') selectBox('needs'); if (e.key !== 'c') return; }
  if (mod || e.altKey) return;
  // Keyboard actions never animate: they must feel instant.
  switch (e.key) {
    case 'j': case 'ArrowDown': if (!state.open) { state.sel = Math.min(state.sel + 1, state.rows.length - 1); render(); } e.preventDefault(); break;
    case 'k': case 'ArrowUp': if (!state.open) { state.sel = Math.max(state.sel - 1, 0); render(); } e.preventDefault(); break;
    case 'Enter': case 'o': {
      const row = !state.open && state.rows[state.sel];
      if (row) row.draft ? openDraft(row) : openMessage(row);
      break;
    }
    case 'Escape': if (state.open) closeMessage(); break;
    case 'e': archive(); break;
    case 'h': e.preventDefault(); openSnooze(true); break;
    case 'm': e.preventDefault(); openMove(true); break;
    case 'r': if (state.open) { e.preventDefault(); reply(true); } break;
    case 'a': if (state.opened?.reply_all_cc) { e.preventDefault(); reply(true, true); } break;
    case 'f': if (state.open) { e.preventDefault(); forward(true); } break;
    case 'd': if (state.open && $('aiBtn')) { e.preventDefault(); openAiMenu(true); } break;
    case 'c': e.preventDefault(); openCompose({}, true); break;
    case 'z': undo(); break;
    case 'Tab': e.preventDefault(); selectBox(state.box === 'needs' ? 'other' : 'needs'); break; // from Sent/Drafts: back to the inbox
    case '/': e.preventDefault(); $('q').focus(); $('q').select(); break;
  }
});

if (tauri) tauri.event.listen('synced', (ev) => afterSync(ev.payload));

(async () => {
  await Promise.all([loadAccounts(), loadAi()]);
  render();
  await sync();
})();

// ---------- Demo backend (browser preview only, made-up mail) ----------
function demoInvoke(cmd, args = {}) {
  const now = Math.floor(Date.now() / 1000), H = 3600;
  const d = (window.__demo ||= {
    accounts: [{ id: 1, email: 'me@icloud.com', provider: 'icloud', label: 'Personal' }, { id: 2, email: 'me@gmail.com', provider: 'gmail' }],
    folders: [{ account_id: 1, name: 'Receipts' }, { account_id: 1, name: 'Trips' }, { account_id: 1, name: 'Dzie&AUI-o Pomocy' }, { account_id: 2, name: 'Shopping' }],
    filters: [{ id: 1, field: 'from', value: 'amazon', account_id: 2, target: 'folder:Shopping' }],
    rows: [
      [1, 2, 'Mia Novak', 'mia@example.com', 'Saturday plans?', 'Thinking lunch at the river place, then a walk if the weather holds. You in?', 1, 'needs', false],
      [2, 1, 'Tomasz Lis', 'tomasz@example.com', 'Re: Quote for the kitchen', 'Updated the numbers like you asked. The tiles are cheaper if we order this week.', 2, 'needs', false, 'inbox', 'me@icloud.com', true],
      [3, 1, 'Dr. Ewa Malik', 'clinic@example.com', 'Appointment moved', 'Your visit is now Thursday at 14:30. Reply to confirm or pick another time.', 4, 'needs', true],
      [4, 2, 'Jonas Berg', 'jonas@example.com', 'Draft for Monday', 'Could you look over the intro before Monday? It is the second section that bugs me.', 26, 'needs', true],
      [5, 1, 'Landlord', 'landlord@example.com', 'Heating check on the 12th', 'A technician will come by between 9 and 12. Please let me know if that works.', 80, 'needs', true],
      [6, 2, 'Weekly Digest', 'newsletter@digest.example', 'Five things worth reading', 'This week: slow software, fast mornings, and why nobody reads newsletters.', 3, 'other', false],
      [7, 1, 'Airline Deals', 'no-reply@air.example', 'Winter sale is on', 'Fly somewhere warm from 49. Offer ends Sunday.', 30, 'other', true],
      [8, 2, 'Me', 'me@gmail.com', 'Re: Saturday plans?', 'Yes, count me in! See you at noon.', 0.5, 'needs', true, 'sent', 'mia@example.com'],
      [9, 1, 'Me', 'me@icloud.com', 'Re: Quote for the kitchen', 'Thanks! Could you check the tile price again? It looked high.', 50, 'needs', true, 'sent', 'tomasz@example.com'],
      [10, 1, 'Tomasz Lis', 'tomasz@example.com', 'Quote for the kitchen', 'Here is the first quote for the kitchen. Tiles, sink and labour included.', 60, 'needs', true],
      [11, 1, 'Me', 'me@icloud.com', 'Deposit back?', 'Hi, just checking when the deposit will be returned.', 74, 'needs', true, 'sent', 'landlord@example.com'],
    ].map(([id, account_id, from_name, from_addr, subject, preview, ago, box, seen, kind = 'inbox', to_addr = 'me@icloud.com', has_files = false]) => ({ id, account_id, provider: account_id === 1 ? 'icloud' : 'gmail', kind, from_name, from_addr, to_addr, subject, preview, date: now - ago * H, box, seen, has_files, snooze_until: 0 })),
    drafts: [],
  });
  if (!d.threads) { // conversations and one "No reply yet" reminder
    d.threads = true;
    d.rows.forEach((r) => { r.thread = [2, 9, 10].includes(r.id) ? 'kitchen' : null; });
    d.rows.find((r) => r.id === 11).snooze_until = -(now - 2 * H);
  }
  d.people ||= [
    { addr: 'tomasz@example.com', name: 'Tomasz Lis', saved: true },
    { addr: 'mia@example.com', name: 'Mia Novak', saved: false },
    { addr: 'jonas@example.com', name: 'Jonas Berg', saved: false },
    { addr: 'landlord@example.com', name: 'Landlord', saved: false },
  ];
  const ok = (v) => new Promise((r) => setTimeout(() => r(v), 60));
  const key = (r) => Math.max(r.date, Math.abs(r.snooze_until));
  const group = (rows) => { // one row per conversation, newest first (rows arrive sorted)
    const seen = new Map();
    rows.forEach((r) => {
      const k = r.thread || r.id, g = seen.get(k);
      if (!g) seen.set(k, { ...r, count: 1, ids: r.kind === 'sent' ? [] : [r.id] });
      else { g.count++; g.seen &&= r.seen; if (r.kind !== 'sent') g.ids.push(r.id); }
    });
    return [...seen.values()];
  };
  switch (cmd) {
    case 'list_accounts': return ok(d.accounts);
    case 'sync': return ok({ added: 0, errors: [] });
    case 'list_messages': {
      const q = (args.query || '').toLowerCase();
      const asleep = (r) => r.snooze_until > now;
      const box = (r, b) => (r.kind === 'inbox' && r.box === b && !asleep(r)) || (b === 'needs' && r.kind === 'sent' && r.snooze_until < 0);
      const inView = (r) => (args.mailbox.startsWith('folder:') ? r.kind === args.mailbox : args.mailbox === 'sent' ? r.kind === 'sent' : args.mailbox === 'snoozed' ? asleep(r) : box(r, args.mailbox));
      const sorted = (f) => d.rows.filter(f).sort((a, b) => key(b) - key(a));
      let rows = sorted((r) => (q ? (r.from_name + r.to_addr + r.subject + r.preview).toLowerCase().includes(q) : inView(r)) && (!args.account || r.account_id === args.account));
      if (!q && args.mailbox !== 'snoozed') rows = group(rows);
      else rows = rows.map((r) => ({ ...r, count: 1, ids: [r.id] }));
      const n = (f) => d.rows.filter(f).length;
      return ok({ rows, counts: { needs: group(sorted((r) => box(r, 'needs'))).length, other: group(sorted((r) => box(r, 'other'))).length, sent: n((r) => r.kind === 'sent'), drafts: d.drafts.length, snoozed: n(asleep) } });
    }
    case 'open_message': {
      const r = d.rows.find((x) => x.id === args.id);
      const files = r.id === 2 ? [{ name: 'kitchen-quote.pdf', size: 184320, mime: 'application/pdf' }] : [];
      // Email 3 is plain text (follows dark mode); the others are HTML (white paper).
      if (r.id === 3) return ok({ ...r, files, plain: true, sent: false, cc_addr: '', reply_all_cc: '', reply_addr: r.from_addr, text: r.preview, to_addr: 'me@icloud.com', has_remote_images: false,
        html: `<!DOCTYPE html><html class="plain"><head><meta name="color-scheme" content="light dark"><style>html{font:14px/1.6 -apple-system,system-ui,sans-serif;color:#1d1d1f}body{margin:0}pre{white-space:pre-wrap;font:inherit;margin:0}@media (prefers-color-scheme: dark){html{color:#e8e8ed}}</style></head><body><pre>Hello,\n\n${esc(r.preview)}\n\nKind regards,\nClinic reception</pre></body></html>` });
      // 6 and 7 are newsletters: trackers removed, an unsubscribe way. 2 quotes the email before it.
      const extra = { 6: { trackers: 2, links_cleaned: 3, has_remote_images: true, unsubscribe: 'post' }, 7: { trackers: 1, unsubscribe: 'web' } }[r.id] || {};
      extra.saved_contact = !!d.people.find((p) => p.addr === r.from_addr && p.saved);
      const quote = r.id === 2 ? `<div class="gmail_quote"><p>On Mon, Adam wrote:</p><blockquote>Thanks! Could you check the tile price again? It looked high.</blockquote></div>` : '';
      return ok({ ...r, files, plain: false, sent: r.kind === 'sent', cc_addr: r.id === 1 ? 'ola@example.com' : '', reply_all_cc: r.id === 1 ? 'ola@example.com' : '', reply_addr: r.kind === 'sent' ? r.to_addr : r.from_addr, text: r.preview, to_addr: r.kind === 'sent' ? r.to_addr : 'me@icloud.com', has_remote_images: false, trackers: 0, unsubscribe: '', ...extra, html: `<!DOCTYPE html><html><head><style>html{font:14px/1.6 -apple-system,system-ui,sans-serif;color:#1d1d1f}body{margin:0}</style></head><body><p>Hi,</p><p>${esc(r.preview)}</p><p>Talk soon</p>${quote}<p><a href="https://example.com">A link</a></p></body></html>` });
    }
    case 'list_people': return ok([...d.people].sort((a, b) => b.saved - a.saved));
    case 'save_contact': {
      const p = d.people.find((x) => x.addr === args.addr);
      if (p) Object.assign(p, { name: args.name.trim() || p.name, saved: true });
      else d.people.push({ addr: args.addr, name: args.name.trim(), saved: true });
      return ok();
    }
    case 'remove_contact': d.people = d.people.filter((x) => x.addr !== args.addr); return ok();
    case 'conversation': {
      const r = d.rows.find((x) => x.id === args.id);
      return ok(r.thread ? d.rows.filter((x) => x.thread === r.thread && x.id !== r.id).sort((a, b) => a.date - b.date) : []);
    }
    case 'unsubscribe': {
      const r = d.rows.find((x) => x.id === args.id);
      return ok(r.id === 7 ? 'Finish unsubscribing on the page that just opened' : `Unsubscribed from ${r.from_name}`);
    }
    case 'send':
      if (!args.to.includes('@')) return Promise.reject(`“${args.to}” is not a valid email address.`);
      d.drafts = d.drafts.filter((x) => x.id !== args.draftId);
      d.rows.push({ snooze_until: args.remindAt || 0, has_files: args.files.length > 0, id: Date.now(), account_id: args.account, provider: args.account === 1 ? 'icloud' : 'gmail', kind: 'sent', from_name: 'Me', from_addr: 'me', to_addr: args.to, subject: args.subject, preview: args.body.slice(0, 120), date: Math.floor(Date.now() / 1000), box: 'needs', seen: true });
      return ok();
    case 'save_draft': {
      const id = args.id ?? Date.now();
      const old = d.drafts.find((x) => x.id === id);
      const files = args.files ?? old?.files ?? [];
      d.drafts = [{ id, account_id: args.account, to_addr: args.to, cc_addr: args.cc, subject: args.subject, body: args.body, reply_to_id: args.replyToId, updated: Math.floor(Date.now() / 1000), files, has_files: files.length > 0, send_at: old?.send_at ?? null, remind_at: old?.remind_at ?? null }, ...d.drafts.filter((x) => x.id !== id)];
      return ok(id);
    }
    case 'list_drafts': return ok(d.drafts.filter((x) => !args.account || x.account_id === args.account));
    case 'draft_files': return ok(d.drafts.find((x) => x.id === args.id)?.files || []);
    case 'message_files': return ok(args.id === 2 ? [{ name: 'kitchen-quote.pdf', mime: 'application/pdf', data: btoa('%PDF-1.4 demo') }] : []);
    case 'save_attachment': return ok('kitchen-quote.pdf');
    case 'add_outlook': return Promise.reject('This is the browser demo. Open the real app to sign in with Microsoft.');
    case 'schedule_draft': Object.assign(d.drafts.find((x) => x.id === args.id), { send_at: args.sendAt, remind_at: args.remindAt }); return ok();
    case 'ai_settings': return ok(d.ai ||= { url: 'http://localhost:11434/v1', model: 'llama3.2', notes: '' });
    case 'set_ai_settings': d.ai = { url: args.settings.url.trim().replace(/\/+$/, ''), model: args.settings.model.trim(), notes: args.settings.notes.trim() }; return ok();
    case 'check_ai': return new Promise((r) => setTimeout(() => r(['llama3.2', 'qwen3:8b', 'gemma3']), 400));
    case 'ai_draft': return new Promise((r) => setTimeout(() => r(`Hi Ola,\n\nThanks for the quote. ${args.instruction ? args.instruction.trim() + '. ' : ''}Could you tell me when [day] works for the start?\n\nBest,\nAdam`), 900));
    case 'delete_draft': d.drafts = d.drafts.filter((x) => x.id !== args.id); return ok();
    case 'list_folders': return ok(d.folders);
    case 'sync_folder':
      if (args.folder === 'Trips' && !d.rows.some((r) => r.kind === 'folder:Trips')) d.rows.push({ id: 50, account_id: 1, provider: 'icloud', kind: 'folder:Trips', from_name: 'Rail Co', from_addr: 'tickets@rail.example', to_addr: 'me@icloud.com', subject: 'Your tickets to Gdańsk', preview: 'Seat 42, coach 7. Have a good trip.', date: now - 40 * H, box: 'needs', seen: true, has_files: false, snooze_until: 0 });
      return ok(0);
    case 'create_folder': if (!args.name.trim()) return Promise.reject('Give the folder a name.'); d.folders.push({ account_id: args.account, name: args.name.trim() }); return ok(args.name.trim());
    case 'move_message': { const r = d.rows.find((x) => x.id === args.id); r.kind = args.folder === 'INBOX' ? 'inbox' : `folder:${args.folder}`; return ok(); }
    case 'rename_account': d.accounts.find((a) => a.id === args.id).label = args.label.trim() || null; return ok();
    case 'list_filters': return ok(d.filters);
    case 'add_filter': if (!args.value.trim()) return Promise.reject('Type what the filter should look for.'); d.filters.push({ id: Date.now(), field: args.field, value: args.value.trim(), account_id: args.account, target: args.target }); return ok();
    case 'delete_filter': d.filters = d.filters.filter((f) => f.id !== args.id); return ok();
    case 'snooze': d.rows.find((r) => r.id === args.id).snooze_until = args.until; return ok();
    case 'archive': d.rows = d.rows.filter((r) => r.id !== args.id); return ok();
    case 'set_sender_box': (d.rules ||= {})[args.addr] = args.mailbox; d.rows.forEach((r) => { if (r.from_addr === args.addr) r.box = args.mailbox; }); return ok();
    case 'sender_rules': return ok(Object.entries(d.rules ||= { 'news@shop.example': 'other' }).map(([addr, mailbox]) => ({ addr, mailbox })));
    case 'forget_sender': delete d.rules[args.addr]; return ok();
    case 'open_link': window.open(args.url, '_blank', 'noopener'); return ok();
    case 'add_account': return Promise.reject('This is the browser demo. Open the real app to add accounts.');
    case 'remove_account': d.accounts = d.accounts.filter((a) => a.id !== args.id); return ok();
  }
  return Promise.reject(`Unknown command ${cmd}`);
}
