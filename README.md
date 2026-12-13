<p align="center">
  <img src="assets/querybook.png" width="128" height="128" alt="Querybook icon">
</p>

<h1 align="center">Querybook</h1>

<p align="center">
  A fast, modern SQLite and SQLCipher browser for macOS, Windows and Linux. Open as many databases as you like, each in its own window.
</p>

<p align="center">
  <a href="https://github.com/KevalKThumar/Querybook/releases/latest"><b>Download</b></a> ·
  <a href="#features">Features</a> ·
  <a href="#keyboard-shortcuts">Shortcuts</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

---

Querybook is an open-source desktop app for exploring and editing SQLite databases,
including SQLCipher 4 encrypted ones. It covers the everyday DB Browser for SQLite
workflow (browse, edit, run SQL, change the schema, import and export) with a
cleaner interface, and every database opens in its own window.

It's built with [Tauri 2](https://tauri.app) and [Leptos](https://leptos.dev) and is
written entirely in Rust. The UI is compiled to WebAssembly. Your data never leaves your
computer: the only network request Querybook makes is the update check, and only if you allow it.

## Features

**Databases and windows**
- One database per window, with as many open at once as you like. Opening a file that is already open brings its window to the front.
- Open and create databases, with recent files on the welcome screen.
- Opens `.db`, `.db3`, `.sqlite`, `.sqlite3` and `.sqlcipher` files from Finder, File Explorer or the Linux file manager (double-click or **Open With**). On Windows and Linux, a file opened while Querybook is running goes to the running app.
- Light, dark and system themes.

**Encryption (SQLCipher 4)**
- Opens encrypted databases with a passphrase or a raw key (64 or 96 hex characters).
- **Saved passwords** (Settings › Saved Passwords…): keywords such as `Orders, Shoplog` pick the password for a file by its name or extension, so it opens without asking. Share the list with your team as JSON (Export… / Import…).
- Can create an encrypted database, encrypt an existing one, change its key, or remove encryption.
- Uses SQLCipher 4 default settings only: page size 4096, KDF 256,000 iterations, HMAC and KDF SHA512, plaintext header 0. These are the defaults DB Browser for SQLite and the `sqlcipher` CLI use.

**Browse and edit**
- Virtual-scrolling grid that stays smooth on tables with hundreds of thousands of rows.
- Sort by any column and filter per column. Plain text matches "contains"; you can also use `=`, `<>`, `>`, `<`, `>=` and `<=`.
- Edit cells inline, set NULL, insert, duplicate and delete rows.
- **Write Changes / Revert Changes**: nothing is saved automatically. Every change (grid edits, schema changes, imports, and statements you run in the SQL editor or from a `.sql` script) is held in a savepoint until you write it (⌘S, or Ctrl+S on Windows) or revert it. Closing a window with unwritten changes asks whether to **Save**, **Don't Save** or **Cancel**.
- Select single cells, cell ranges or whole rows (via the row numbers), as in a spreadsheet.
- Copy, Copy with headers, or Copy as SQL `INSERT` statements.
- Resize columns by dragging a header edge; double-click the edge to fit the contents.
- **Adjust rows to contents** grows each row to show its wrapped text.
- **Foreign keys**: follow a value to the row it references in the parent table.
- **Cell inspector**: view the full text, pretty-printed JSON, or a hex dump of BLOBs (the first 64 KiB), and edit the value there.

**SQL editor**
- Syntax highlighting and autocomplete for tables, columns (including `alias.`), functions and keywords.
- Run the statement under the cursor (⇧↵ or ⌘↵), the selection, or everything. Stop a long-running query.
- **Explain** shows `EXPLAIN QUERY PLAN` for the statement.
- **Format** (⇧⌥F) lays out SQL: uppercase keywords, one clause per line. Only whitespace and keyword case change, never the meaning.
- **Snippets**: save and reuse SQL across all your databases.
- Query history per database. Results appear in the same grid, with the inspector.

**Schema**
- Structure view for each table or view: columns, indexes and the `CREATE` statement.
- Create tables (primary key, autoincrement, NOT NULL, UNIQUE, defaults, `WITHOUT ROWID`) with a live SQL preview.
- Rename tables; add, rename and drop columns; create and drop indexes; drop any object.

**Import and export**
- Import CSV or TSV into a new or existing table, with a preview and a choice of separator.
- Run a `.sql` script. If it has its own `BEGIN … COMMIT`, that joins the pending changes as well, so the script is only saved when you write the changes.
- Export a table to CSV.
- Export tables and views as SQL: tick one, several or all of them (the **SQL** button on a table's Browse tab ticks just that table). For each table the script can drop it and create it again (or keep it with `CREATE … IF NOT EXISTS`) and insert the rows it has now. You can also export the schema only or the data only (optionally deleting the existing rows first), include indexes and triggers, write column names in each INSERT, put several rows in one INSERT, and wrap everything in a transaction.

**Database tab**
- File size, free space, page size, encoding, journal mode, auto-vacuum, user version, application ID, object counts, and the SQLite and SQLCipher versions.
- One-click **Integrity check**, **Quick check**, **Foreign key check**, **Optimize** and **VACUUM**.
- Turn foreign-key enforcement on or off.

**Change history**
- The **History** tab lists the last 3 saves made to the database, newest first. Each save shows when it was made, the tables, views, indexes and triggers it created, changed or dropped (with their SQL), and the rows it inserted, updated and deleted, with old and new values (an update shows only the columns that changed).
- Every save is recorded, whether it came from Write Changes (⌘S / Ctrl+S), **Save** when closing, or a `COMMIT` in the SQL editor. Reverted changes, and edits that end up where they started, aren't listed.
- The history stays on this computer, in Querybook's app data folder, and never goes into the database file. Each database has its own, and it's kept until you **Clear history**. It belongs to the file's path, so a moved or renamed database starts a new one.
- For an encrypted database the history is encrypted with that database's key, and changes when the key does. Only someone who can open the database can read it.
- Up to 1,000 rows of each save are kept with their values; past that, rows are only counted. Long text is cut at 200 characters, and BLOBs are shown by size.

**Updates**
- Querybook asks once whether to check for updates automatically. With your yes it checks at launch and once a day; **Help › Check for Updates…** always works. You can change your answer in Settings.
- When a new version is out, a small card says so. **What's New…** shows the release notes, then **Update Now** downloads it, installs it and restarts; **Later** waits until the next launch; **Skip This Version** waits for the one after.
- An update never installs while a window has unwritten changes: write or revert them first.
- The check fetches one file, `latest.json`, from this repository's GitHub release. Nothing about you or your databases is sent. Every update is signed, and Querybook refuses one whose signature doesn't match.
- Installed from a `.deb` or `.rpm`? You're told about the update and update through your package manager or the download page.

**Help and crash reports**
- The **Help** button (top right, also on the Welcome screen) has Keyboard Shortcuts (⌘/), Settings (⌘,), Report a Problem, Crash Reports, Open Logs Folder and About.
- If Querybook quits, a window stops working, or a window stays blank, a crash report is saved **on your computer**. The next launch offers to show it. Nothing is sent: **Crash Reports** shows the whole report, and you choose to copy it, save it, or open a prefilled GitHub issue to attach it to.
- Reports and the log record what went wrong (the error, the code location, the version and OS), never your SQL, data, keys or file names.
- A window that stops working, or doesn't finish loading, offers **Reload Window**. Reloading keeps the changes you haven't written yet.

## Install

### macOS

1. Download the latest `Querybook_x.y.z_aarch64.dmg` from **[Releases](https://github.com/KevalKThumar/Querybook/releases/latest)**. A zipped `Querybook.app` is there too.
2. Open the `.dmg` and drag **Querybook** into **Applications**.
3. **First launch.** Querybook is open source and not notarized by Apple, so macOS blocks it the first time. Either:
   - Try to open it, then go to **System Settings → Privacy & Security** and click **Open Anyway**; or
   - Run this once in Terminal:
     ```sh
     xattr -dr com.apple.quarantine /Applications/Querybook.app
     ```

Requirements: a Mac with **Apple Silicon** (M1 or later). Intel Macs are not supported by the release builds yet, but you can build from source.

### Windows

Download the latest `Querybook_x.y.z_x64-setup.exe` from **[Releases](https://github.com/KevalKThumar/Querybook/releases/latest)**
and run it. It installs for the current user (no admin rights needed) and registers the
SQLite file types.

If SmartScreen says "Windows protected your PC", click **More info**, then **Run anyway**.
Signed installers ([code signing policy](#code-signing-policy)) can still show this while a
new release builds up its reputation.

Requirements: Windows 10 or 11 (x64). WebView2 is already part of both.

### Linux

Download one of these from **[Releases](https://github.com/KevalKThumar/Querybook/releases/latest)**:

- **Debian, Ubuntu, Mint:** `Querybook_x.y.z_amd64.deb`, then
  `sudo apt install ./Querybook_x.y.z_amd64.deb`
- **Fedora, openSUSE, RHEL:** `Querybook-x.y.z-1.x86_64.rpm`, then
  `sudo dnf install ./Querybook-x.y.z-1.x86_64.rpm`
- **Any distribution, no install:** `Querybook_x.y.z_amd64.AppImage`, then
  `chmod +x Querybook_x.y.z_amd64.AppImage` and run it.

The `.deb` and `.rpm` add Querybook to the app menu and register it for SQLite files.

Requirements: x64 with glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36 or newer).

### Make Querybook the default for SQLite files

**macOS:** in Finder, select any `.sqlite` (or `.db`) file, press **⌘I**, choose **Querybook** under
**Open with**, then click **Change All…**. Each file extension is set separately.

**Windows:** right-click a `.sqlite` (or `.db`) file, choose **Open with → Choose another app**,
pick **Querybook** and click **Always**. Each file extension is set separately.

**Linux:** right-click a `.sqlite` (or `.db`) file, choose **Open With…** (or **Properties → Open
With**), pick **Querybook** and set it as the default.

## Keyboard shortcuts

On macOS, Ctrl works wherever ⌘ is listed. On Windows, use Ctrl for ⌘, Alt for ⌥ and Shift for ⇧. The app's own hints and menus show the Windows names.

| Where | Shortcut | Action |
|---|---|---|
| Window | ⌘O / ⌘N | Open / new database |
| | ⌘T | New SQL tab |
| | ⌘S | Write changes (when there are any) |
| | ⌘/ | Keyboard shortcuts |
| | ⌘, | Settings |
| | Esc | Close a dialog or menu |
| Grid | Arrows, ⇧ + arrows | Move, extend a cell range |
| | ⌘↑ / ⌘↓, Home / End, PageUp / PageDown | First / last row, first / last column, page |
| | ↵ or F2 (or double-click) | Edit cell. ↵ saves, Esc cancels |
| | ⌫ | Set the selected cells to NULL, or delete the selected rows |
| | ⌘C / ⇧⌘C | Copy / copy with headers |
| | ⌘A | Select all rows |
| Inspector | ⌘↵ | Apply the edited value |
| SQL editor | ⇧↵ or ⌘↵ | Run the statement under the cursor, or the selection |
| | ⇧⌥F | Format SQL |
| | ⌃Space | Show suggestions (↑↓ to choose, ↵ or Tab to accept) |
| | Tab | Insert indent |

## Build from source

Prerequisites:

- **macOS:** the Xcode Command Line Tools.
- **Windows 10/11:** Visual Studio 2022 (Community or Build Tools) with the
  **Desktop development with C++** workload, and [Strawberry Perl](https://strawberryperl.com)
  (`winget install StrawberryPerl.StrawberryPerl`). SQLCipher uses OpenSSL on Windows, and
  OpenSSL's build needs a native Windows Perl; the Perl bundled with Git doesn't work. Point the
  build at Strawberry Perl once, then open a new terminal:
  ```powershell
  setx OPENSSL_SRC_PERL C:\Strawberry\perl\bin\perl.exe
  ```
- **Linux (Debian/Ubuntu):** Tauri's libraries, plus Perl and a C compiler for OpenSSL:
  ```sh
  sudo apt install build-essential perl libwebkit2gtk-4.1-dev librsvg2-dev \
    libayatana-appindicator3-dev libxdo-dev patchelf
  ```

Then, on any platform:

```sh
# Rust (https://rustup.rs), then:
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
cargo install tauri-cli --version "^2" --locked
```

Run it in development:

```sh
cargo tauri dev                      # hot-reloads the UI
cargo tauri dev -- -- path/to.db     # open a database straight away
```

On macOS, build the app and the disk image:

```sh
cargo tauri build --bundles app,dmg
# → target/release/bundle/macos/Querybook.app
# → target/release/bundle/dmg/Querybook_<version>_aarch64.dmg
```

On Windows, build the installer:

```sh
cargo tauri build
# → target/release/bundle/nsis/Querybook_<version>_x64-setup.exe
# → target/release/querybook.exe   (runs without installing)
```

On Linux, build the packages:

```sh
cargo tauri build
# → target/release/bundle/appimage/Querybook_<version>_amd64.AppImage
# → target/release/bundle/deb/Querybook_<version>_amd64.deb
# → target/release/bundle/rpm/Querybook-<version>-1.x86_64.rpm   (needs rpm installed)
```

The first Windows or Linux build compiles OpenSSL from source, which takes a few minutes.

Stop any running `cargo tauri dev` before a release build. Its Trunk dev server
rewrites `dist/`, which the release build packages.

Run the tests:

```sh
cargo test -p shared -p querybook     # SQL builders, formatter, encryption flows
cargo test -p querybook-ui --lib      # UI logic that runs natively
```

Test the built app end to end through its real UI with
[agent-desktop](https://github.com/vercel-labs/agent-desktop) (`npm install -g agent-desktop`).
It takes the keyboard and mouse for a few minutes:

```sh
scripts/e2e-macos.sh                  # macOS: the app from cargo tauri build; or pass a path to Querybook.app
node scripts/e2e-windows-linux.mjs    # Windows, or Linux on X11: target/release/querybook(.exe); or pass a path
```

On Linux without a desktop, the same test runs in Docker (it builds the app in a volume):

```sh
docker build -t querybook-e2e-linux -f scripts/e2e-linux.Dockerfile scripts
docker run --rm --shm-size=1g -v "$PWD":/src -v querybook-linux-target:/src/target \
  -v querybook-linux-cargo:/root/.cargo/registry querybook-e2e-linux
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the project layout and conventions.

## Known limitations

- Composite (multi-column) foreign keys can't be followed yet.
- Copying from the grid only includes rows that have already been loaded (scrolled into view).
- Copy as SQL writes BLOB values as `NULL`. Binary cells can be inspected but not edited.
- **Adjust rows to contents** estimates text height, so very long lines can occasionally be clipped.
- Format clears the SQL editor's undo history.
- SQL results show at most 5,000 rows.
- macOS releases are Apple Silicon only and not notarized.

## Code signing policy

Free code signing for Windows is provided by [SignPath.io](https://about.signpath.io),
with a certificate by the [SignPath Foundation](https://signpath.org).

- Committers and reviewers: [Keval Thumar](https://github.com/KevalKThumar)
- Approvers: [Keval Thumar](https://github.com/KevalKThumar)

Only builds made by this repository's [Release workflow](.github/workflows/release.yml) from
`main` are signed, and each signing request is approved by hand.

**Privacy:** this program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it.

## License

Querybook is dual-licensed under either of

- [MIT license](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option. It bundles SQLCipher, SQLite, Bootstrap and Bootstrap Icons, plus OpenSSL in
Windows and Linux builds; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Querybook is an independent project. It is not affiliated with DB Browser for SQLite
or Zetetic (SQLCipher), and contains no code from DB Browser for SQLite.
