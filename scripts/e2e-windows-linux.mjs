// End-to-end test of the Windows and Linux app with agent-desktop (npm install -g
// agent-desktop), through UI Automation on Windows and AT-SPI on Linux. Drives the real UI on
// throwaway databases, plain then SQLCipher-encrypted: Import SQL (a script's BEGIN … COMMIT
// waits for Write Changes; ATTACH, re-keying and file-level PRAGMAs, VACUUM and extensions are
// refused), Ctrl+S, Revert, the SQL editor (not held to Import SQL's limits), the close prompt
// (Cancel / Don't Save), encrypt → reopen → unlock; saved passwords (Settings › Saved
// Passwords…: add, Export…, Import… a team file, a keyword in the name opens the file, the
// Unlock dialog's saved-password menu and Save this password, a wrong saved password falls
// back to the dialog); then the Help menu, Settings and About, the blank-window watchdog
// (Reload keeps pending changes), a crash and the report the next launch offers, and that the
// logs folder holds no paths, keys or data.
//
// It takes the mouse and keyboard for a few minutes (WebView text fields only take real
// input), so don't type while it runs. It borrows the clipboard and puts its text back, and
// keeps your saved passwords and update answer aside while it runs.
// Querybook must not be running: it's single-instance, so a launch would hand the test's
// files to that window.
// Linux needs an X11 session with a window manager (agent-desktop focuses windows and sends
// keys through X11) and the AT-SPI bus, as any desktop session has; on a server, see
// scripts/e2e-linux.Dockerfile.
//
//   node scripts/e2e-windows-linux.mjs               # target/release/querybook(.exe)
//   node scripts/e2e-windows-linux.mjs "C:\path\to\querybook.exe"
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdtempSync, readdirSync, readFileSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const WIN = process.platform === 'win32';
const APP = resolve(process.argv[2] ?? `target/release/querybook${WIN ? '.exe' : ''}`);
// Windows: the binary itself (spawnSync can't run npm's .cmd shim). Linux: the one on PATH.
const AD = WIN ? join(process.env.APPDATA ?? '', 'npm/node_modules/agent-desktop/bin/agent-desktop-win32-x64.exe') : 'agent-desktop';
// The app's settings and logs folders (Tauri's app_config_dir and app_log_dir).
const ID = 'com.kevalthumar.querybook';
const CONFIG = join(WIN ? process.env.APPDATA ?? '' : process.env.XDG_CONFIG_HOME || join(homedir(), '.config'), ID);
const LOGS = join(WIN ? process.env.LOCALAPPDATA ?? '' : process.env.XDG_DATA_HOME || join(homedir(), '.local/share'), ID, 'logs');
const DIR = mkdtempSync(join(tmpdir(), 'querybook-e2e-'));
const DB = join(DIR, 'shop.db');
const KEY = 'e2e-pass-42';
const KEY2 = 'e2e-pass-43';
const TEAMPASS = 'e2e-team-pass-44';
const slash = (p) => p.replaceAll('\\', '/');
let fails = 0;

// ── helpers ──
const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
/** Run agent-desktop; its JSON envelope ({ ok, data, error }). */
function ad(...args) {
  const r = spawnSync(AD, args, { encoding: 'utf8', timeout: 60_000 });
  try { return JSON.parse(r.stdout); } catch { return { ok: false, error: { message: r.stderr || r.stdout } }; }
}
function check(what, got, want) {
  if (got === want) console.log(`✓ ${what}`);
  else { console.log(`✗ ${what}: got ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`); fails++; }
}
/** What plain SQLite reads from the file on disk (rows, or "ERR <message>"). */
function q(sql, path = DB) {
  try {
    const db = new DatabaseSync(path, { readOnly: true });
    try { return db.prepare(sql).all(); } finally { db.close(); }
  } catch (e) { return `ERR ${e.message}`; }
}
const tables = () => { const r = q("SELECT group_concat(name) AS t FROM sqlite_master WHERE type = 'table'"); return typeof r === 'string' ? r : r[0].t; };
const running = () => (WIN
  ? execFileSync('tasklist', ['/FI', 'IMAGENAME eq querybook.exe', '/NH'], { encoding: 'utf8' }).includes('querybook.exe')
  : spawnSync('pgrep', ['-x', 'querybook']).status === 0);
// The WebView nests its content deep: at the default --max-depth 10 only the toolbar and status
// bar are in reach, and a wait for anything else (toasts, the sidebar) never matches.
const deep = ['--max-depth', '40', '--timeout-ms', '8000'];
const waitText = (text, ms = 8000) => ad('snapshot', '--app', 'querybook', ...deep, '-w', `:${text}`, '--wait-timeout', String(ms)).ok;
const waitGone = (text, ms = 8000) => ad('snapshot', '--app', 'querybook', ...deep, '--wait-for-gone', `:${text}`, '--wait-timeout', String(ms)).ok;
const see = (what, text, ms) => check(what, waitText(text, ms) ? 'on screen' : 'not on screen', 'on screen');
/** First element with this role whose name contains `name`, retried while the UI renders. */
function ref(role, name, ...more) {
  for (let i = 0; i < 25; i++) {
    const r = ad('find', '--app', 'querybook', '--role', role, ...(name ? ['--name', name] : []), ...more, '--first');
    if (r.data?.match?.ref_id) return r.data.match.ref_id;
    sleep(400);
  }
  return null;
}
function click(role, name, ...more) {
  const r = ref(role, name, ...more);
  if (!r) return console.log(`  (no ${role} "${name}")`);
  ad('click', r);
}
const front = () => ad('--headed', 'focus-window', '--app', 'querybook');
// `press --app` needs focus it can verify inside the WebView, which it rarely gets, so bring
// Querybook to the front and press system-wide.
const key = (combo) => { front(); ad('--headed', 'press', combo); };
// agent-desktop has no Windows names for / and , so there those shortcuts go through SendKeys
// ("^/" = Ctrl+/); Linux takes X keysym names.
const sendKeys = (keys) => {
  if (!WIN) return key({ '^/': 'ctrl+slash', '^,': 'ctrl+comma' }[keys]);
  front();
  spawnSync('powershell', ['-NoProfile', '-Command', `Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('${keys}')`]);
};
/** Answer a native dialog titled `title` by clicking `button`; false if it never came up. */
function answer(title, button, ms = 10_000) {
  for (let t = 0; t < ms; t += 500) {
    const w = ad('list-windows', '--app', 'querybook').data?.find((x) => x.title === title);
    if (w) {
      const b = ad('find', '--window-id', w.id, '--role', 'button', '--name', button, '--exact', '--first').data?.match?.ref_id;
      if (b) { ad('click', b); return true; }
    }
    sleep(500);
  }
  return false;
}
/** Centres of the elements with this role (and state), in screen pixels, top to bottom. */
function centres(role, state) {
  const out = [];
  const walk = (n) => {
    if (n.role === role && (!state || n.states?.includes(state)) && n.bounds?.width) {
      out.push([Math.round(n.bounds.x + n.bounds.width / 2), Math.round(n.bounds.y + n.bounds.height / 2)]);
    }
    n.children?.forEach(walk);
  };
  const s = ad('snapshot', '--app', 'querybook', '--include-bounds', '--max-depth', '40', '--timeout-ms', '8000');
  if (s.data?.tree) walk(s.data.tree);
  return out;
}
// Text goes in by paste: the password fields are unnamed twins (no ref can tell them apart,
// so they're clicked by position), and pasting is one edit where per-key input drops keys.
function paste(text) { ad('clipboard-set', text); key('ctrl+a'); key('ctrl+v'); }
function pasteAt([x, y], text) { front(); ad('--headed', 'mouse-click', '--xy', `${x},${y}`); paste(text); }
function launch(path, ready = 'button:Import SQL') {
  spawn(APP, [path], { detached: true, stdio: 'ignore' }).unref();
  const ok = ad('snapshot', '--app', 'querybook', '-w', ready, '--wait-timeout', '30000', '--timeout-ms', '20000').ok;
  if (!ok) { console.log(`✗ Querybook didn't open ${path}; stopping.`); process.exit(1); }
}
/** Close the window; answer the close prompt with `answer` if it comes up. */
function closeApp(answer = "Don't Save") {
  // Linux: the window manager's close (the title bar isn't in the accessibility tree). It waits
  // for the app to quit, which the close prompt holds up, so don't wait for it.
  if (WIN) click('button', 'Close', '--exact');
  else spawn(AD, ['close-app', 'querybook'], { detached: true, stdio: 'ignore' }).unref();
  for (let i = 0; i < 10 && running(); i++) {
    const prompt = ad('list-windows', '--app', 'querybook').data?.find((w) => w.title === 'Unsaved changes');
    if (prompt) {
      const b = ad('find', '--window-id', prompt.id, '--role', 'button', '--name', answer, '--exact', '--first').data?.match?.ref_id;
      if (b) ad('click', b);
    }
    sleep(500);
  }
}
/** Answer the native Open or Save dialog that is coming up with `path`. */
function pickFile(path) {
  const titles = WIN ? ['Open', 'Save As'] : ['Open File', 'Save File'];   // the system's own titles
  let dlg;
  for (let i = 0; i < 30 && !dlg; i++) {
    dlg = ad('list-windows', '--app', 'querybook').data?.find((w) => titles.includes(w.title));
    if (!dlg) sleep(300);
  }
  if (!dlg) return console.log('  (the file dialog never came up)');
  if (WIN) {
    // The shell's file view makes this tree large; give the read time.
    const name = ad('find', '--window-id', dlg.id, '--role', 'textfield', '--name', 'File name:', '--exact', '--first', '--timeout-ms', '15000').data?.match?.ref_id;
    ad('set-value', name, path);
  } else {
    // GTK: Ctrl+L opens an Open dialog's location field; a Save dialog's name field takes a whole path.
    ad('--headed', 'focus-window', '--window-id', dlg.id);
    if (dlg.title === 'Open File') ad('--headed', 'press', 'ctrl+l');
    ad('clipboard-set', path);
    ad('--headed', 'press', 'ctrl+a');
    ad('--headed', 'press', 'ctrl+v');
  }
  ad('--headed', 'press', 'return');   // the dialog is in front
  for (let i = 0; i < 20 && ad('list-windows', '--app', 'querybook').data?.some((w) => w.id === dlg.id); i++) sleep(300);
}
/** Toolbar › Import SQL, then pick `file` from DIR in the Open dialog. */
function importSql(file) {
  click('button', 'Import SQL');
  pickFile(join(DIR, file));
}

// ── preflight ──
if (spawnSync(AD, ['version']).error) { console.log(`No agent-desktop at ${AD}. Install it: npm install -g agent-desktop`); process.exit(1); }
if (!existsSync(APP)) { console.log(`No app at ${APP}. Build it first: cargo tauri build --no-bundle`); process.exit(1); }
if (running()) { console.log('Close Querybook first (it is single-instance); the test closes its own window when done.'); process.exit(1); }
const clipboard = ad('clipboard-get').data?.text;
process.on('exit', () => { if (clipboard) ad('clipboard-set', clipboard); else ad('clipboard-clear'); });
process.on('SIGINT', () => process.exit(130));   // Ctrl+C still puts things back
// Saved passwords live in the settings folder: keep the user's in DIR (where they stay if the
// test is killed) and start with none, so the locked files below reach the Unlock dialog.
const PWFILE = join(CONFIG, 'passwords.json');
const PWKEPT = join(DIR, 'passwords.json.saved');
if (existsSync(PWFILE)) { copyFileSync(PWFILE, PWKEPT); unlinkSync(PWFILE); }
process.on('exit', () => {
  if (existsSync(PWKEPT)) { copyFileSync(PWKEPT, PWFILE); unlinkSync(PWKEPT); }
  else if (existsSync(PWFILE)) unlinkSync(PWFILE);
});

// ── fixtures ──
const db = new DatabaseSync(DB);
db.exec(`CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT UNIQUE, notes TEXT);
INSERT INTO customers VALUES (1,'Ada','ada@example.com',NULL),(2,'Grace','grace@example.com','vip'),(3,'Linus','linus@example.com',NULL);`);
db.close();
const scripts = {
  // An exported script: its own BEGIN … COMMIT joins the pending changes.
  'good.sql': "BEGIN TRANSACTION;\nPRAGMA foreign_keys = ON;\nCREATE TABLE imported (id INTEGER PRIMARY KEY, v TEXT);\nINSERT INTO imported VALUES (1, 'one'), (2, 'two');\nCOMMIT;\n",
  'attach.sql': `INSERT INTO customers (name) VALUES ('Mallory');\nATTACH DATABASE '${slash(join(DIR, 'evil.db'))}' AS evil;\n`,
  'rekey.sql': "PRAGMA rekey = 'stolen';\n",
  'journal.sql': 'PRAGMA journal_mode = WAL;\n',
  'vacuum.sql': `VACUUM INTO '${slash(join(DIR, 'copy.db'))}';\n`,
  'extension.sql': "SELECT load_extension('evil');\n",
  'pending.sql': "INSERT INTO customers (name) VALUES ('Zed');\n",
  'good2.sql': 'CREATE TABLE secret (id INTEGER PRIMARY KEY);\nINSERT INTO secret VALUES (42);\n',
};
for (const [f, s] of Object.entries(scripts)) writeFileSync(join(DIR, f), s);
console.log(`Test files in ${DIR}\n`);

// ── Plain database ──
launch(DB);
check('opens the database', ad('list-windows', '--app', 'querybook').data?.[0]?.title, 'shop.db');

importSql('good.sql');
see("Import SQL runs an exported script", 'Ran 5 statements.');
see('…and its changes wait for Write Changes', 'Unsaved changes');
check("…so the script's COMMIT didn't write the file", tables(), 'customers');
key('ctrl+s');
waitGone('Unsaved changes');
check('Ctrl+S writes the import', JSON.stringify(q('SELECT v FROM imported ORDER BY id')), '[{"v":"one"},{"v":"two"}]');

importSql('attach.sql');
see('ATTACH is refused, naming the statement', "Statement 2: Import SQL doesn't run ATTACH.");
check('…and reached no other file', existsSync(join(DIR, 'evil.db')), false);
see('…the statement before it waits as a pending change', 'Unsaved changes');
click('button', 'Revert');
waitGone('Unsaved changes');
check('Revert drops it', JSON.stringify(q("SELECT count(*) AS n FROM customers WHERE name = 'Mallory'")), '[{"n":0}]');

importSql('rekey.sql');
see('PRAGMA rekey is refused', "Import SQL doesn't run PRAGMA rekey.");
check('…and the file is still plain SQLite', tables(), 'customers,imported');
importSql('journal.sql');
see('PRAGMA journal_mode = WAL is refused', "Import SQL doesn't run PRAGMA journal_mode.");
check('…and the file keeps its journal mode', JSON.stringify(q('PRAGMA journal_mode')), '[{"journal_mode":"delete"}]');
importSql('vacuum.sql');
see('VACUUM INTO is refused', "Import SQL doesn't run VACUUM statements.");
check('…and wrote no copy', existsSync(join(DIR, 'copy.db')), false);
importSql('extension.sql');
see('load_extension() is refused', "Import SQL doesn't run load_extension().");

// The SQL editor runs what the user types.
key('ctrl+t');
const editor = ref('textfield', 'Write SQL here');
ad('--headed', 'focus', editor);
paste('PRAGMA journal_mode');
click('button', 'Run all');
see("the SQL editor isn't held to Import SQL's limits", '1 statement · 0 rows changed · 1 row returned');

// The close prompt.
importSql('pending.sql');
waitText('Unsaved changes');
closeApp('Cancel');
check('Cancel in the close prompt keeps the window open', running(), true);
closeApp("Don't Save");
check("Don't Save closes without writing", `${running()} ${JSON.stringify(q("SELECT count(*) AS n FROM customers WHERE name = 'Zed'"))}`, 'false [{"n":0}]');

// ── Encrypted database ──
launch(DB);
click('button', 'Encryption');
waitText('Encryption settings');
const fields = centres('textfield', 'secure');
check('encrypting asks for the password twice', fields.length, 2);
for (const f of fields) pasteAt(f, KEY);
click('button', 'Encrypt', '--exact');
waitGone('Encryption settings', 15000);
see('the status bar reads SQLCipher 4', 'SQLCipher 4', 15000);
check('plain SQLite can no longer read the file', tables(), 'ERR file is not a database');

importSql('rekey.sql');
see('PRAGMA rekey is refused on an encrypted database', "Import SQL doesn't run PRAGMA rekey.");
importSql('good2.sql');
see('Import SQL runs on an encrypted database', 'Ran 2 statements.');
key('ctrl+s');
waitGone('Unsaved changes');
closeApp();
check('closes once saved', running(), false);

launch(DB, ':Unlock');
const [unlock] = centres('textfield', 'secure');
if (unlock) pasteAt(unlock, KEY);
key('return');
// The Unlock dialog itself mentions SQLCipher 4, so wait for it to close first.
check('the original key still unlocks it (the import did not re-key it)',
  waitGone('Unlock', 15000) && waitText('SQLCipher 4', 15000) ? 'unlocked' : 'still locked', 'unlocked');
see("…and the encrypted import's table was written", 'secret');
closeApp();

// ── Saved passwords ──
// shop.db is now encrypted with KEY: its copies are the locked files below.
const locked = (name) => { const p = join(DIR, name); copyFileSync(DB, p); return p; };
const saved = () => { try { return JSON.parse(readFileSync(PWFILE, 'utf8')).entries; } catch { return []; } };
const PLAIN = join(DIR, 'plain.db');
{ const d = new DatabaseSync(PLAIN); d.exec('CREATE TABLE t (id INTEGER PRIMARY KEY);'); d.close(); }
launch(PLAIN);
sendKeys('^,');
click('button', 'Saved Passwords…');
see('Settings › Saved Passwords… opens the list', 'No saved passwords yet');
function addPassword(name, keywords, password) {
  click('button', 'Add Password');
  waitText('Add a password');
  // The form focuses Name; Tab goes on to Keywords and Password, and Return saves.
  paste(name); key('tab'); paste(keywords); key('tab'); paste(password); key('return');
}
addPassword('E2E', 'Orders, Shoplog', KEY);
see('…Add Password saves one', 'Saved “E2E”');
check('…to passwords.json, with its keywords', saved().map((e) => `${e.name} ${e.keywords.join(',')}`)[0], 'E2E Orders,Shoplog');
if (!WIN) check('…readable only by the user', existsSync(PWFILE) && (statSync(PWFILE).mode & 0o777).toString(8), '600');
addPassword('Wrong', 'mismatch', KEY2);
see('…a second one', 'Saved “Wrong”');
const shown = JSON.stringify(ad('snapshot', '--app', 'querybook', ...deep).data ?? '');
check('the list never shows a password', [KEY, KEY2].filter((k) => shown.includes(k)).length, 0);

const exported = join(DIR, 'exported.json');
click('button', 'Export…');
pickFile(exported);
waitText('Passwords exported to', 10000);
check('Export… writes the list as JSON', (() => {
  try { const v = JSON.parse(readFileSync(exported, 'utf8')); return `${v.version} ${v.entries.length}`; } catch (e) { return e.message; }
})(), '1 2');

// Import merges by name: E2E gains a keyword, Team is added.
const team = join(DIR, 'team-passwords.json');
writeFileSync(team, JSON.stringify({ version: 1, entries: [
  { name: 'e2e', key: { mode: 'Passphrase', value: KEY }, keywords: ['teamkw'] },
  { name: 'Team', key: { mode: 'Passphrase', value: TEAMPASS }, keywords: ['teamfile'] },
] }));
click('button', 'Import…');
pickFile(team);
see('Import… merges a team file', 'Imported: 1 new, 1 updated.');
check('…by name, keeping the keywords', saved().map((e) => `${e.name}:${e.keywords.join(',')}`).join(' '),
  'E2E:Orders,Shoplog,teamkw Wrong:mismatch Team:teamfile');
key('escape');
closeApp();

// A keyword in the extension opens the file with no Unlock dialog.
launch(locked('pw-1.Orders'));
see('a saved password whose keyword is in the name opens the file', 'Opened with the saved password “E2E”', 15000);
check('…without the Unlock dialog', waitText('Unlock pw-1.Orders', 1000) ? 'shown' : 'not shown', 'not shown');
closeApp();

// No keyword matches: the Unlock dialog's menu fills the password; Save keeps it for .enc files.
launch(locked('other.enc'));
waitText('Unlock other.enc', 15000);
// A closed <select> takes arrow keys here (not on macOS): Down picks the first entry.
ad('--headed', 'focus', ref('combobox', 'Saved password'));
key('down');
let picked;
for (let i = 0; i < 10 && picked !== 'E2E — Orders, Shoplog, teamkw'; i++) {
  picked = ad('find', '--app', 'querybook', '--role', 'combobox', '--name', 'Saved password', '--first').data?.match?.value;
  if (picked !== 'E2E — Orders, Shoplog, teamkw') sleep(400);
}
check('…picking it fills the dialog', picked, 'E2E — Orders, Shoplog, teamkw');
click('checkbox', 'Save this password for .enc files');
// Return in the password field submits; a button named Open would also match the toolbar's.
const [pw] = centres('textfield', 'secure');
if (pw) { front(); ad('--headed', 'mouse-click', '--xy', `${pw[0]},${pw[1]}`); }
key('return');
check("the Unlock dialog's saved-password menu unlocks it",
  waitGone('Unlock other.enc', 15000) && waitText('SQLCipher 4', 15000) ? 'unlocked' : 'still locked', 'unlocked');
see('…and Save this password keeps it', 'Saved the password for .enc files.');
check('…on the entry that holds it', saved().find((e) => e.name === 'E2E')?.keywords.join(','), 'Orders,Shoplog,teamkw,enc');
closeApp();
launch(locked('again.enc'));
see('…so the next .enc file opens by itself', 'Opened with the saved password “E2E”', 15000);
closeApp();

// A matching password that's wrong falls back to the dialog, saying so.
launch(locked('mismatch.db'));
waitText('Unlock mismatch.db', 15000);
see('a wrong saved password falls back to the Unlock dialog', 'No saved password opened this file.');
const [typed] = centres('textfield', 'secure');
if (typed) pasteAt(typed, KEY);
key('return');
check('…where typing the key still opens it', waitGone('Unlock mismatch.db', 15000) ? 'unlocked' : 'still locked', 'unlocked');
closeApp();

// ── Help, Settings, About ──
const DB2 = join(DIR, 'help.db');
{ const d = new DatabaseSync(DB2); d.exec("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT); INSERT INTO notes VALUES (1, 'private-note-text');"); d.close(); }
// The updater's answer lives in the same app data as an installed Querybook: keep the user's.
const updaterPrefs = join(CONFIG, 'updater.json');
const savedPrefs = existsSync(updaterPrefs) ? readFileSync(updaterPrefs) : null;
if (savedPrefs) unlinkSync(updaterPrefs);
process.on('exit', () => {
  if (savedPrefs) writeFileSync(updaterPrefs, savedPrefs);
  else if (existsSync(updaterPrefs)) unlinkSync(updaterPrefs);
});
launch(DB2);
see('first launch asks once whether to check for updates', 'Check for updates automatically?', 15000);
click('button', "Don't Check", '--exact');
check("…Don't Check answers it, and the question goes away", waitGone('Check for updates automatically?') ? 'gone' : 'still there', 'gone');
check('…and the answer is saved', existsSync(updaterPrefs) && JSON.parse(readFileSync(updaterPrefs, 'utf8')).auto_check, false);

click('button', 'Help', '--exact');
see('the Help button opens its menu', 'Crash Reports…');
see('…with Check for Updates', 'Check for Updates…');
click('button', 'Check for Updates…');
// No release has a latest.json yet (or this is the newest): any of these answers is a working check.
let answered = false;
for (let i = 0; i < 15 && !answered; i++) {
  answered = ['newest version', "Couldn't check for updates", 'is available'].some((t) => waitText(t, 700));
}
check('a manual update check answers', answered, true);
key('escape');
click('button', 'Help', '--exact');
click('button', 'Keyboard Shortcuts');
see('…Keyboard Shortcuts lists the shortcuts', 'Write changes (when there are any)');
key('escape');
waitGone('Write changes (when there are any)');
sendKeys('^/');
see('Ctrl+/ opens Keyboard Shortcuts', 'Format SQL');
key('escape');
sendKeys('^,');
see('Ctrl+, opens Settings', 'Appearance');
see('…with the automatic update switch', 'Check for updates automatically');
key('escape');
click('button', 'Help', '--exact');
click('button', 'About Querybook');
see('About shows the version', 'Version 1.');
key('escape');

// ── A blank window: the watchdog offers Reload, which keeps pending changes ──
closeApp();
spawn(APP, [DB2], { detached: true, stdio: 'ignore', env: { ...process.env, QUERYBOOK_E2E_NO_READY: '1' } }).unref();
waitText('Import SQL', 30000);
key('ctrl+t');
ad('--headed', 'focus', ref('textfield', 'Write SQL here'));
paste("INSERT INTO notes (body) VALUES ('pending-before-reload')");
click('button', 'Run all');
see('a change is pending before the reload', 'Unsaved changes');
let stall;
for (let i = 0; i < 60 && !stall; i++) {
  stall = ad('list-windows', '--app', 'querybook').data?.find((w) => w.title === "This window didn't finish loading");
  if (!stall) sleep(1000);
}
check('a window that never reports ready gets the watchdog dialog', Boolean(stall), true);
if (stall) {
  const b = ad('find', '--window-id', stall.id, '--role', 'button', '--name', 'Reload Window', '--exact', '--first').data?.match?.ref_id;
  if (b) ad('click', b);
}
see('…Reload Window brings the window back with its changes still pending', 'Unsaved changes', 20000);
check('…and nothing was written', JSON.stringify(q("SELECT count(*) AS n FROM notes WHERE body = 'pending-before-reload'", DB2)), '[{"n":0}]');
// The watchdog fires again after the reload (the variable still ignores app_ready): Close Window
// from it goes through the usual close prompt.
check('…Close Window in the watchdog dialog asks about the pending change',
  answer("This window didn't finish loading", 'Close Window', 40_000) && answer('Unsaved changes', "Don't Save"), true);
for (let i = 0; i < 20 && running(); i++) sleep(500);
check("…and Don't Save closes it without writing",
  `${running()} ${JSON.stringify(q("SELECT count(*) AS n FROM notes WHERE body = 'pending-before-reload'", DB2))}`, 'false [{"n":0}]');

// ── A crash: the next launch offers the report ──
spawn(APP, [DB2], { detached: true, stdio: 'ignore', env: { ...process.env, QUERYBOOK_E2E_CRASH: 'backend' } }).unref();
for (let i = 0; i < 30 && !running(); i++) sleep(300);
for (let i = 0; i < 40 && running(); i++) sleep(300);
check('the test crash ends the app', running(), false);
launch(DB2);
see('the next launch says Querybook quit unexpectedly', 'Querybook quit unexpectedly', 15000);
click('button', 'View Report');
see('…View Report shows the crash', 'E2E test crash', 10000);
ad('clipboard-set', '');
click('button', 'Copy');   // its name starts with the icon
sleep(800);
const copied = ad('clipboard-get').data?.text ?? '';
check('…Copy puts the whole report on the clipboard', copied.includes('Kind: BackendPanic') && copied.includes('Backtrace:'), true);
key('escape');
closeApp();

// Nothing private in the logs folder: no paths, passwords, or data from the databases.
const leaks = [];
const scan = (dir) => {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) scan(p);
    else {
      const text = readFileSync(p, 'utf8');
      for (const secret of [DIR, slash(DIR), 'shop.db', 'help.db', 'other.enc', KEY, KEY2, TEAMPASS, 'private-note-text', 'pending-before-reload', 'Mallory']) {
        if (text.includes(secret)) leaks.push(`${e.name}: ${secret}`);
      }
    }
  }
};
if (existsSync(LOGS)) scan(LOGS);
check('crash reports and the log hold no paths, keys or data', leaks.join(', '), '');

console.log(fails ? `\n${fails} check(s) failed.` : '\nAll checks passed.');
process.exitCode = fails ? 1 : 0;
