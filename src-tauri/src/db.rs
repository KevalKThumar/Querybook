//! Per-window SQLite/SQLCipher sessions and the SQL gateway the UI talks to.
//!
//! Only SQLCipher 4 defaults are used: we never touch `cipher_default_*`
//! pragmas (they are process-wide and would leak into other windows).

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Batch, Connection, ErrorCode, InterruptHandle, Statement, params_from_iter};
use shared::history::HistoryPage;
use shared::{
    AppError, Cell, ErrorKind, ExecOutcome, FileKind, KeyInput, ResultSet, ScriptOutcome, SessionInfo, sql,
};

use crate::history::{Journal, Store};

/// Max rows one query returns to the UI.
// ponytail: fixed cap; the grid pages with LIMIT/OFFSET so only the SQL editor hits it.
pub const ROW_CAP: usize = 5_000;

/// Most row keys one grid keeps (`Session::build_keys`); bigger results page with LIMIT/OFFSET.
// ponytail: ~32 B per key, so up to ~64 MB per open grid; keep rowids as i64 if that ever matters.
pub const KEYSET_CAP: usize = 2_000_000;

/// One grid's row keys, in grid order, flattened (`width` values per row).
struct Keyset {
    generation: u32,
    width: usize,
    keys: Vec<Value>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn sql_err(e: rusqlite::Error) -> AppError {
    match e.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => AppError::new(ErrorKind::Interrupted, "Query cancelled."),
        _ => AppError::new(ErrorKind::Sqlite, e.to_string()),
    }
}

pub fn io_err(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorKind::Io, e.to_string())
}

pub fn invalid(msg: impl Into<String>) -> AppError {
    AppError::new(ErrorKind::Invalid, msg)
}

fn no_db() -> AppError {
    AppError::new(ErrorKind::NoDatabase, "No database is open in this window.")
}

/// Classify a file by its first 16 bytes.
pub fn file_kind(path: &Path) -> FileKind {
    let mut header = Vec::with_capacity(16);
    match fs::File::open(path).and_then(|f| f.take(16).read_to_end(&mut header)) {
        Err(_) | Ok(0) => FileKind::New,
        Ok(_) if header == b"SQLite format 3\0" => FileKind::Plain,
        Ok(_) => FileKind::Encrypted,
    }
}

/// Open `path`, apply the key (if any) and prove it decrypts.
pub fn open_conn(path: &Path, key: Option<&KeyInput>) -> Result<Connection, AppError> {
    if let Some(k) = key {
        k.validate().map_err(invalid)?;
    }
    let conn = Connection::open(path).map_err(sql_err)?;
    if let Some(k) = key {
        conn.pragma_update(None, "key", k.pragma_value()).map_err(sql_err)?;
    }
    // PRAGMA key never fails; the first read is what tells us the key was right.
    match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)) {
        Ok(_) => {}
        Err(e) if e.sqlite_error_code() == Some(ErrorCode::NotADatabase) => {
            return Err(match key {
                Some(_) => AppError::new(
                    ErrorKind::WrongKey,
                    "Wrong password or key, or the file is not a SQLCipher 4 database.",
                ),
                None => AppError::new(ErrorKind::NeedsKey, "This database is encrypted. Enter its password."),
            });
        }
        Err(e) => return Err(sql_err(e)),
    }
    conn.busy_timeout(Duration::from_secs(5)).map_err(sql_err)?;
    Ok(conn)
}

pub fn to_value(c: &Cell) -> Result<Value, AppError> {
    Ok(match c {
        Cell::Null => Value::Null,
        Cell::Int(s) => s.parse().map(Value::Integer).unwrap_or_else(|_| Value::Text(s.clone())),
        Cell::Real(s) => s.parse().map(Value::Real).unwrap_or_else(|_| Value::Text(s.clone())),
        Cell::Text(s) => Value::Text(s.clone()),
        Cell::Blob(_) => return Err(invalid("Blob values can't be used as parameters.")),
    })
}

pub fn to_cell(v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(i) => Cell::Int(i.to_string()),
        ValueRef::Real(f) => Cell::Real(format!("{f:?}")),
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(s) => Cell::Text(s.to_string()),
            Err(_) => Cell::Blob(t.len()),
        },
        ValueRef::Blob(b) => Cell::Blob(b.len()),
    }
}

fn values(params: &[Cell]) -> Result<Vec<Value>, AppError> {
    params.iter().map(to_value).collect()
}

fn collect(stmt: &mut Statement<'_>, params: Vec<Value>, cap: usize) -> Result<ResultSet, AppError> {
    let columns: Vec<String> = stmt.column_names().map(String::from).collect();
    let n = columns.len();
    let mut out = ResultSet { columns, ..Default::default() };
    let mut rows = stmt.query(params_from_iter(params)).map_err(sql_err)?;
    while let Some(row) = rows.next().map_err(sql_err)? {
        if out.rows.len() == cap {
            out.truncated = true;
            break;
        }
        out.rows.push((0..n).map(|i| row.get_ref(i).map(to_cell)).collect::<Result<_, _>>().map_err(sql_err)?);
    }
    Ok(out)
}

pub fn query(conn: &Connection, sql: &str, params: &[Cell]) -> Result<ResultSet, AppError> {
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    collect(&mut stmt, values(params)?, ROW_CAP)
}

/// Every row of `sql`, flattened, with its width; None when it has more than `cap` rows.
fn read_keys(conn: &Connection, sql: &str, params: &[Cell], cap: usize) -> Result<Option<(usize, Vec<Value>)>, AppError> {
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    let width = stmt.column_count();
    let mut rows = stmt.query(params_from_iter(values(params)?)).map_err(sql_err)?;
    let mut keys = Vec::new();
    while let Some(row) = rows.next().map_err(sql_err)? {
        if keys.len() == cap * width {
            return Ok(None);
        }
        for i in 0..width {
            keys.push(row.get::<_, Value>(i).map_err(sql_err)?);
        }
    }
    Ok(Some((width, keys)))
}

pub fn execute(conn: &Connection, sql: &str, params: &[Cell]) -> Result<ExecOutcome, AppError> {
    let affected = conn.execute(sql, params_from_iter(values(params)?)).map_err(sql_err)? as u64;
    Ok(ExecOutcome { affected, in_txn: !conn.is_autocommit() })
}

/// [`Session::exec_script`] on a bare connection, without the change history.
#[cfg(test)]
pub fn exec_script(conn: &Connection, sql: &str) -> ScriptOutcome {
    run_script(conn, sql, None, None)
}

/// What Import SQL's authorizer turned down in the statement being prepared,
/// for the error message ("PRAGMA rekey", "ATTACH"…).
#[derive(Clone, Default)]
struct Refused(Arc<Mutex<Option<String>>>);

impl Refused {
    fn message(what: &str) -> String {
        format!("Import SQL doesn't run {what}. Remove it from the script, or run it yourself in the SQL editor.")
    }
}

/// The authorizer an imported script runs under. A `.sql` file can come from
/// anyone, so it may change this database's tables and rows (which wait for
/// Write Changes) and nothing else: no other files (ATTACH), no PRAGMA that
/// re-keys the database or changes how its file is stored, no extensions.
fn import_authorizer(refused: Refused) -> impl FnMut(AuthContext<'_>) -> Authorization + Send + 'static {
    const FUNCTIONS: [&str; 2] = ["load_extension", "sqlcipher_export"];
    move |ctx| {
        let what = match ctx.action {
            AuthAction::Attach { .. } => "ATTACH".to_string(),
            AuthAction::Detach { .. } => "DETACH".to_string(),
            AuthAction::Pragma { pragma_name, pragma_value }
                if !sql::import_allows_pragma(pragma_name, pragma_value.is_some()) =>
            {
                format!("PRAGMA {pragma_name}")
            }
            AuthAction::Function { function_name } if FUNCTIONS.iter().any(|f| f.eq_ignore_ascii_case(function_name)) => {
                format!("{function_name}()")
            }
            _ => return Authorization::Allow,
        };
        *lock(&refused.0) = Some(what);
        Authorization::Deny
    }
}

/// Run every statement in `sql`; keep the rows of the last one that returns columns.
/// `import`: Import SQL. The script's own BEGIN / COMMIT join the pending
/// changes, and statements that could end them or reach outside this database
/// are refused (the caller installs [`import_authorizer`] for the rest).
/// `journal` records what each statement changes, for the change history.
fn run_script(conn: &Connection, sql: &str, import: Option<&Refused>, journal: Option<&Journal>) -> ScriptOutcome {
    let start = Instant::now();
    let before = conn.total_changes();
    let mut out = ScriptOutcome::default();
    let mut batch = Batch::new(conn, sql);
    loop {
        let step = batch.next().map_err(sql_err).and_then(|stmt| match stmt {
            None => Ok(false),
            Some(mut st) => {
                let text = st.expanded_sql().unwrap_or_default();
                if import.is_some() {
                    if let Some(keyword) = sql::import_refuses(&text) {
                        return Err(invalid(Refused::message(&format!("{keyword} statements"))));
                    }
                    if sql::is_txn_end(&text) {
                        return Ok(true);
                    }
                    if sql::is_txn_begin(&text) {
                        if conn.is_autocommit() {
                            begin_edit(conn, journal)?;
                        }
                        return Ok(true);
                    }
                }
                begin_pending_for(conn, &st, journal)?;
                let tracked = journal.map(|j| j.before(conn, &text));
                let ran = if st.column_count() > 0 {
                    collect(&mut st, vec![], ROW_CAP).map(|rs| out.result = Some(rs))
                } else {
                    st.execute([]).map(|_| ()).map_err(sql_err)
                };
                if let (Some(j), Some(b)) = (journal, tracked) {
                    j.after(conn, b, ran.is_ok());
                }
                ran.map(|_| true)
            }
        });
        match step {
            Ok(true) => out.statements += 1,
            Ok(false) => break,
            Err(e) => {
                // "not authorized" says nothing; name what the authorizer turned down.
                let refused = import.and_then(|r| lock(&r.0).take()).map(|what| Refused::message(&what));
                out.error = Some(format!("Statement {}: {}", out.statements + 1, refused.unwrap_or(e.message)));
                break;
            }
        }
    }
    out.affected = conn.total_changes() - before;
    out.millis = start.elapsed().as_millis() as u64;
    out.in_txn = !conn.is_autocommit();
    out
}

/// Open the pending savepoint before a statement that writes, unless a
/// transaction is already open. SQLite's own read-only flag decides: SELECT,
/// BEGIN / COMMIT / SAVEPOINT / RELEASE and ATTACH / DETACH don't open it.
/// VACUUM and PRAGMA run as they are (see `runs_outside_transaction`).
fn begin_pending_for(conn: &Connection, st: &Statement, journal: Option<&Journal>) -> Result<(), AppError> {
    if !conn.is_autocommit() || st.readonly() || st.expanded_sql().is_some_and(|s| sql::runs_outside_transaction(&s)) {
        return Ok(());
    }
    begin_edit(conn, journal)
}

/// Open the pending savepoint, and start recording before anything is written.
fn begin_edit(conn: &Connection, journal: Option<&Journal>) -> Result<(), AppError> {
    conn.execute_batch(sql::BEGIN_EDIT).map_err(sql_err)?;
    if let Some(j) = journal {
        j.start(conn);
    }
    Ok(())
}

/// Copy the main database of `conn` into a new file at `target`, encrypted
/// with `key` (plain when None). Keeps `user_version`, which
/// `sqlcipher_export` doesn't carry over.
pub fn export_copy(conn: &Connection, target: &Path, key: Option<&KeyInput>) -> Result<(), AppError> {
    let key_value = key.map(KeyInput::pragma_value).unwrap_or_default();
    conn.execute("ATTACH DATABASE ?1 AS qb_target KEY ?2", (target.to_string_lossy(), key_value)).map_err(sql_err)?;
    let copied = conn.query_row("SELECT sqlcipher_export('qb_target')", [], |_| Ok(())).and_then(|_| {
        let v: i64 = conn.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
        conn.execute_batch(&format!("PRAGMA qb_target.user_version = {v}"))
    });
    conn.execute_batch("DETACH DATABASE qb_target").map_err(sql_err)?;
    copied.map_err(sql_err)
}

/// One database bound to one window.
pub struct Session {
    /// None for an empty (welcome) window.
    pub path: Option<PathBuf>,
    /// Declared before `journal`: its preupdate hook points into the journal,
    /// so the connection must be dropped first.
    conn: Mutex<Option<Connection>>,
    /// Kept outside `conn` so cancel works while a running query holds that lock.
    interrupt: Mutex<Option<InterruptHandle>>,
    /// Current key; needed to reopen the original if an encryption change fails.
    key: Mutex<Option<KeyInput>>,
    /// What the pending changes did, for the change history.
    journal: Journal,
    /// Where this database's saves are kept (None: not recorded).
    history: Option<Store>,
    /// Row keys per open data grid (its slot), so pages are index lookups, not scans.
    keysets: Mutex<HashMap<u32, Keyset>>,
}

impl Session {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            conn: Mutex::new(None),
            interrupt: Mutex::new(None),
            key: Mutex::new(None),
            journal: Journal::default(),
            history: None,
            keysets: Mutex::new(HashMap::new()),
        }
    }

    /// Keep the change history of this database in `dir`.
    pub fn with_history(mut self, dir: Option<PathBuf>) -> Self {
        self.history = dir.zip(self.path.as_deref()).map(|(dir, path)| Store::new(dir, path));
        self
    }

    pub fn info(&self) -> SessionInfo {
        // A busy lock means a query is running, so it's connected.
        let connected = self.conn.try_lock().map_or(true, |g| g.is_some());
        SessionInfo {
            path: self.path.as_ref().map(|p| p.display().to_string()),
            name: self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map_or("Querybook".into(), |n| n.to_string_lossy().into_owned()),
            kind: self.path.as_deref().map_or(FileKind::New, file_kind),
            connected,
            encrypted: lock(&self.key).is_some(),
            pending: self.has_pending(),
        }
    }

    fn install(&self, conn: Connection, key: Option<KeyInput>, slot: &mut Option<Connection>) {
        self.journal.attach(&conn);
        if let Some(h) = &self.history {
            h.forget();
        }
        *lock(&self.interrupt) = Some(conn.get_interrupt_handle());
        *lock(&self.key) = key;
        *slot = Some(conn);
    }

    pub fn connect(&self, key: Option<KeyInput>) -> Result<SessionInfo, AppError> {
        let path = self.path.as_ref().ok_or_else(no_db)?;
        let is_new = file_kind(path) == FileKind::New;
        let conn = open_conn(path, key.as_ref())?;
        if is_new {
            // Write page 1 now so a new file gets its (encrypted) header immediately.
            conn.execute_batch("PRAGMA user_version = 0").map_err(sql_err)?;
        }
        self.install(conn, key, &mut lock(&self.conn));
        Ok(self.info())
    }

    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T, AppError>) -> Result<T, AppError> {
        let guard = lock(&self.conn);
        f(guard.as_ref().ok_or_else(no_db)?)
    }

    /// One statement from the UI (grid edits, schema changes, Write / Revert).
    pub fn execute(&self, sql: &str, params: &[Cell]) -> Result<ExecOutcome, AppError> {
        let out = self.with_conn(|c| {
            let before = self.journal.before(c, sql);
            let out = execute(c, sql, params);
            self.journal.after(c, before, out.is_ok());
            out
        });
        self.store_saves();
        out
    }

    /// Run a script from the SQL editor. Nothing is saved automatically: the
    /// first statement that writes opens the pending savepoint, so it waits for
    /// Write Changes like any grid edit. A COMMIT typed in the script is a save.
    pub fn exec_script(&self, sql: &str) -> Result<ScriptOutcome, AppError> {
        let out = self.with_conn(|c| Ok(run_script(c, sql, None, Some(&self.journal))));
        self.store_saves();
        out
    }

    /// Run a `.sql` file (Import SQL). The script's own `BEGIN … COMMIT` joins
    /// the pending changes: BEGIN opens the savepoint and COMMIT / END leave it
    /// open, so nothing reaches the file until the user writes the changes.
    /// The file may not be the user's own, so it runs under [`import_authorizer`].
    pub fn exec_import(&self, sql: &str) -> Result<ScriptOutcome, AppError> {
        let out = {
            let mut guard = lock(&self.conn);
            let conn = guard.as_mut().ok_or_else(no_db)?;
            let refused = Refused::default();
            conn.authorizer(Some(import_authorizer(refused.clone()))).map_err(sql_err)?;
            let out = run_script(conn, sql, Some(&refused), Some(&self.journal));
            // Only the import is restricted: the grid and the SQL editor run what the user asks.
            conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>).map_err(sql_err)?;
            out
        };
        self.store_saves();
        Ok(out)
    }

    /// Write the pending changes to the file (COMMIT), if there are any:
    /// Write Changes, Ctrl+S, or Save when closing.
    pub fn write_pending(&self) -> Result<(), AppError> {
        let out = self.with_conn(|c| {
            if c.is_autocommit() {
                return Ok(());
            }
            let before = self.journal.before(c, sql::WRITE_CHANGES);
            let out = c.execute_batch(sql::WRITE_CHANGES).map_err(sql_err);
            self.journal.after(c, before, out.is_ok());
            out
        });
        self.store_saves();
        out
    }

    /// Keep the saves the journal recorded. A failure is logged, never fatal:
    /// the changes are already in the file.
    fn store_saves(&self) {
        let saves = self.journal.take_finished();
        let Some(store) = self.history.as_ref().filter(|_| !saves.is_empty()) else { return };
        let key = lock(&self.key).clone();
        for entry in &saves {
            if let Err(e) = store.append(key.as_ref(), entry) {
                crate::applog::warn(&format!("history: couldn't keep a save ({:?})", e.kind));
            }
        }
    }

    /// The latest `limit` saves of this database, newest first.
    pub fn change_history(&self, limit: u32) -> Result<HistoryPage, AppError> {
        match &self.history {
            Some(store) => store.recent(lock(&self.key).as_ref(), limit),
            None => Ok(HistoryPage::default()),
        }
    }

    pub fn clear_change_history(&self) -> Result<(), AppError> {
        match &self.history {
            Some(store) => store.clear(lock(&self.key).as_ref()),
            None => Ok(()),
        }
    }

    /// Uncommitted changes exist (a savepoint/transaction is open).
    pub fn has_pending(&self) -> bool {
        // ponytail: a busy (running) connection is not checked; add a flag if that matters.
        self.conn.try_lock().is_ok_and(|g| g.as_ref().is_some_and(|c| !c.is_autocommit()))
    }

    pub fn cancel(&self) {
        if let Some(h) = lock(&self.interrupt).as_ref() {
            h.interrupt();
        }
    }

    /// Run `sql` (from `sql::select_keys`) and keep its keys as grid `slot`'s list, unless
    /// the slot already holds a newer generation. Returns the row count, or None when the
    /// list would pass KEYSET_CAP (the grid then pages with LIMIT/OFFSET).
    pub fn build_keys(&self, slot: u32, generation: u32, sql: &str, params: &[Cell]) -> Result<Option<usize>, AppError> {
        let read = self.with_conn(|c| read_keys(c, sql, params, KEYSET_CAP))?;
        let mut sets = lock(&self.keysets);
        if sets.get(&slot).is_some_and(|k| k.generation > generation) {
            return Ok(None); // a newer list already landed; the grid drops this answer
        }
        Ok(match read {
            Some((width, keys)) => {
                let n = keys.len().checked_div(width).unwrap_or(0);
                sets.insert(slot, Keyset { generation, width, keys });
                Some(n)
            }
            None => {
                sets.remove(&slot);
                None
            }
        })
    }

    /// Rows `offset..offset + n` of grid `slot`'s key list, read with `sql` (from
    /// `sql::select_by_keys`). Empty when that list is gone or from another generation:
    /// the grid has moved on by then.
    pub fn page_by_keys(&self, slot: u32, generation: u32, sql: &str, offset: usize, n: usize) -> Result<ResultSet, AppError> {
        let keys = match lock(&self.keysets).get(&slot) {
            Some(k) if k.generation == generation => {
                let at = |row: usize| (row * k.width).min(k.keys.len());
                k.keys[at(offset)..at(offset + n)].to_vec()
            }
            _ => return Ok(ResultSet::default()),
        };
        self.with_conn(|c| {
            let mut stmt = c.prepare(sql).map_err(sql_err)?;
            collect(&mut stmt, keys, ROW_CAP)
        })
    }

    pub fn drop_keys(&self, slot: u32) {
        lock(&self.keysets).remove(&slot);
    }

    /// Encrypt, re-key or decrypt (key = None) via `sqlcipher_export` into a temp
    /// file next to the original, verified, then atomically renamed over it.
    /// An encrypted database also needs its `current` key.
    pub fn set_encryption(&self, current: &str, key: Option<KeyInput>) -> Result<SessionInfo, AppError> {
        let path = self.path.clone().ok_or_else(no_db)?;
        if let Some(k) = &key {
            k.validate().map_err(invalid)?;
        }
        // Typed the way it was entered to unlock: a passphrase exactly, a raw key as hex in any case.
        let current_ok = match &*lock(&self.key) {
            None => true,
            Some(KeyInput::Passphrase(p)) => p == current,
            Some(KeyInput::RawHex(h)) => h.eq_ignore_ascii_case(current.trim()),
        };
        if !current_ok {
            return Err(AppError::new(ErrorKind::WrongKey, "The current password is wrong."));
        }
        let mut guard = lock(&self.conn);
        let conn = guard.as_ref().ok_or_else(no_db)?;
        if !conn.is_autocommit() {
            return Err(invalid("Write or revert your pending changes first."));
        }
        let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let tmp = path.with_file_name(format!(".{file_name}.querybook-tmp"));
        let _ = fs::remove_file(&tmp);

        let export = || -> Result<(), AppError> {
            export_copy(conn, &tmp, key.as_ref())?;
            // Prove the copy opens with the new key before touching the original.
            let check = open_conn(&tmp, key.as_ref())?;
            let status: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(sql_err)?;
            if status != "ok" {
                return Err(invalid(format!("Integrity check of the new copy failed: {status}")));
            }
            Ok(())
        };
        if let Err(e) = export() {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }

        // Close the original; a WAL/journal left behind would be replayed onto the new file.
        let old_key = lock(&self.key).clone();
        let reopen_original = |slot: &mut Option<Connection>, e: AppError| -> Result<SessionInfo, AppError> {
            let _ = fs::remove_file(&tmp);
            if let Ok(c) = open_conn(&path, old_key.as_ref()) {
                self.install(c, old_key.clone(), slot);
            }
            Err(e)
        };
        if let Err((c, e)) = guard.take().expect("checked above").close() {
            *guard = Some(c);
            let _ = fs::remove_file(&tmp);
            return Err(sql_err(e));
        }
        let side_file = |suffix: &str| PathBuf::from(format!("{}{suffix}", path.display())).exists();
        if side_file("-wal") || side_file("-journal") {
            return reopen_original(&mut guard, invalid("Another program has this database open. Close it and try again."));
        }
        if let Err(e) = fs::rename(&tmp, &path) {
            return reopen_original(&mut guard, io_err(e));
        }
        let conn = open_conn(&path, key.as_ref())?;
        self.install(conn, key.clone(), &mut guard);
        drop(guard);
        // The history is readable with exactly the database's key.
        if let Some(h) = &self.history {
            h.rekey(old_key.as_ref(), key.as_ref());
        }
        Ok(self.info())
    }
}

/// All sessions, keyed by window label.
#[derive(Default)]
pub struct Registry(Mutex<HashMap<String, Arc<Session>>>);

impl Registry {
    pub fn get(&self, label: &str) -> Option<Arc<Session>> {
        lock(&self.0).get(label).cloned()
    }

    pub fn session(&self, label: &str) -> Result<Arc<Session>, AppError> {
        self.get(label).filter(|s| s.path.is_some()).ok_or_else(no_db)
    }

    pub fn insert(&self, label: &str, session: Session) {
        lock(&self.0).insert(label.to_string(), Arc::new(session));
    }

    pub fn remove(&self, label: &str) {
        lock(&self.0).remove(label);
    }

    /// Label of the window that already has `path` open.
    pub fn find_path(&self, path: &Path) -> Option<String> {
        lock(&self.0).iter().find(|(_, s)| s.path.as_deref() == Some(path)).map(|(l, _)| l.clone())
    }

    /// File name of a database with changes waiting to be written, if any window has some.
    /// Installing an update waits for these: it closes the app, and nothing is saved without asking.
    pub fn pending_name(&self) -> Option<String> {
        let sessions: Vec<Arc<Session>> = lock(&self.0).values().cloned().collect();
        sessions.iter().find(|s| s.has_pending()).map(|s| {
            s.path.as_deref().and_then(Path::file_name).map_or("A database".into(), |n| n.to_string_lossy().into_owned())
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("querybook-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn pw(s: &str) -> KeyInput {
        KeyInput::Passphrase(s.into())
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap()
    }

    fn kind_of(r: Result<Connection, AppError>) -> ErrorKind {
        r.err().map(|e| e.kind).expect("expected an error")
    }

    #[test]
    fn encrypted_open_flows() {
        let path = tmp_dir("enc").join("a.db");
        let s = Session::new(Some(path.clone()));
        assert_eq!(s.info().kind, FileKind::New);
        let info = s.connect(Some(pw("it's secret"))).unwrap();
        assert!(info.encrypted && info.connected);
        s.with_conn(|c| c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1),(2);").map_err(sql_err)).unwrap();
        drop(s);

        assert_eq!(file_kind(&path), FileKind::Encrypted);
        assert_eq!(kind_of(open_conn(&path, None)), ErrorKind::NeedsKey);
        assert_eq!(kind_of(open_conn(&path, Some(&pw("nope")))), ErrorKind::WrongKey);
        assert_eq!(count(&open_conn(&path, Some(&pw("it's secret"))).unwrap()), 2);
    }

    #[test]
    fn raw_key_and_new_plain_file() {
        let dir = tmp_dir("raw");
        let raw = KeyInput::RawHex("2DD29CA851E7B56E4697B0E1F08507293D761A05CE4D1B628663F411A8086D99".into());
        let s = Session::new(Some(dir.join("raw.db")));
        s.connect(Some(raw.clone())).unwrap();
        s.with_conn(|c| c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1);").map_err(sql_err)).unwrap();
        drop(s);
        assert_eq!(count(&open_conn(&dir.join("raw.db"), Some(&raw)).unwrap()), 1);
        let raw_as_text = pw("2DD29CA851E7B56E4697B0E1F08507293D761A05CE4D1B628663F411A8086D99");
        assert_eq!(kind_of(open_conn(&dir.join("raw.db"), Some(&raw_as_text))), ErrorKind::WrongKey);

        let plain = Session::new(Some(dir.join("plain.db")));
        plain.connect(None).unwrap();
        assert_eq!(file_kind(&dir.join("plain.db")), FileKind::Plain);
    }

    /// What SQLite plans for `sql` (the detail column of EXPLAIN QUERY PLAN).
    fn plan(s: &Session, sql: &str, params: Vec<Value>) -> Vec<String> {
        s.with_conn(|c| {
            let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).map_err(sql_err)?;
            let rows = st.query_map(params_from_iter(params), |r| r.get::<_, String>(3)).map_err(sql_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
        })
        .unwrap()
    }

    #[test]
    fn key_lists_page_in_grid_order() {
        use shared::sql::{RowKey, select_by_keys, select_keys, select_page};
        let s = Session::new(Some(tmp_dir("keys").join("k.db")));
        s.connect(None).unwrap();
        s.with_conn(|c| {
            c.execute_batch(
                "CREATE TABLE t(name TEXT, n INTEGER);
                 WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r WHERE i < 10)
                 INSERT INTO t SELECT 'row' || i, i % 3 FROM r;
                 CREATE TABLE w(a TEXT, b INTEGER, v TEXT, PRIMARY KEY (a, b)) WITHOUT ROWID;
                 INSERT INTO w VALUES ('x', 2, 'x2'), ('x', 1, 'x1'), ('y', 1, 'y1');",
            )
            .map_err(sql_err)
        })
        .unwrap();

        // n > 0 keeps rows 1,2,4,5,7,8,10; n DESC then rowid: 2,5,8,1,4,7,10.
        let filters = vec![("name".to_string(), "row".to_string()), ("n".to_string(), ">0".to_string())];
        let sort = ("n".to_string(), true);
        let (keys_sql, params) = select_keys("t", &RowKey::Rowid, Some(&sort), &filters);
        assert_eq!(s.build_keys(1, 5, &keys_sql, &params).unwrap(), Some(7));
        let page_sql = select_by_keys("t", &RowKey::Rowid, 3);
        let page = s.page_by_keys(1, 5, &page_sql, 2, 3).unwrap();
        let names: Vec<String> = page.rows.iter().map(|r| r[1].display()).collect();
        assert_eq!(names, ["row8", "row1", "row4"]);
        // Same rows and shape as the LIMIT/OFFSET page.
        let (offset_sql, offset_params) = select_page("t", &RowKey::Rowid, Some(&sort), &filters, 3, 2);
        let by_offset = s.with_conn(|c| query(c, &offset_sql, &offset_params)).unwrap();
        assert_eq!((&page.columns[1..], &page.rows), (&by_offset.columns[1..], &by_offset.rows));
        // The last page is short; n = 0 still brings the column names.
        assert_eq!(s.page_by_keys(1, 5, &select_by_keys("t", &RowKey::Rowid, 1), 6, 1).unwrap().rows[0][1].display(), "row10");
        assert_eq!(s.page_by_keys(1, 5, &select_by_keys("t", &RowKey::Rowid, 0), 7, 0).unwrap().columns[1..], ["name", "n"]);

        // A late answer from an older generation neither replaces the list nor reads it.
        assert_eq!(s.build_keys(1, 4, "SELECT _rowid_ FROM t", &[]).unwrap(), None);
        assert_eq!(s.page_by_keys(1, 5, &page_sql, 0, 3).unwrap().rows.len(), 3);
        assert!(s.page_by_keys(1, 4, &page_sql, 0, 3).unwrap().rows.is_empty());
        // Over the cap: no list.
        assert_eq!(s.with_conn(|c| read_keys(c, "SELECT _rowid_ FROM t", &[], 9)).unwrap(), None);
        assert_eq!(s.with_conn(|c| read_keys(c, "SELECT _rowid_ FROM t", &[], 10)).unwrap().map(|(w, k)| (w, k.len())), Some((1, 10)));

        // Each key is one index lookup, never a scan of the table.
        let p = plan(&s, &page_sql, vec![Value::Integer(1); 3]);
        assert!(p.iter().any(|d| d.starts_with("SEARCH t")) && !p.iter().any(|d| d.starts_with("SCAN t")), "{p:?}");

        // WITHOUT ROWID table: its primary key.
        let pk = RowKey::Pk(vec!["a".into(), "b".into()]);
        let (keys_sql, params) = select_keys("w", &pk, None, &[]);
        assert_eq!(s.build_keys(2, 1, &keys_sql, &params).unwrap(), Some(3));
        let rows = s.page_by_keys(2, 1, &select_by_keys("w", &pk, 3), 0, 3).unwrap().rows;
        assert_eq!(rows.iter().map(|r| r[2].display()).collect::<Vec<_>>(), ["x", "x", "y"]);
        assert_eq!(rows.iter().map(|r| r[4].display()).collect::<Vec<_>>(), ["x1", "x2", "y1"]);
        let p = plan(&s, &select_by_keys("w", &pk, 1), vec![Value::Text("x".into()), Value::Integer(1)]);
        assert!(p.iter().any(|d| d.starts_with("SEARCH t USING PRIMARY KEY")) && !p.iter().any(|d| d.starts_with("SCAN t")), "{p:?}");

        s.drop_keys(1);
        assert!(s.page_by_keys(1, 5, &page_sql, 0, 3).unwrap().rows.is_empty());
    }

    #[test]
    fn set_encryption_round_trip() {
        let path = tmp_dir("rekey").join("r.db");
        let s = Session::new(Some(path.clone()));
        s.connect(None).unwrap();
        s.with_conn(|c| {
            c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1),(2),(3); PRAGMA user_version = 7;")
                .map_err(sql_err)
        })
        .unwrap();

        // plain -> encrypted: there's no current key to give
        assert!(s.set_encryption("", Some(pw("one"))).unwrap().encrypted);
        assert_eq!(file_kind(&path), FileKind::Encrypted);
        assert_eq!(kind_of(open_conn(&path, None)), ErrorKind::NeedsKey);
        assert_eq!(count(&open_conn(&path, Some(&pw("one"))).unwrap()), 3);

        // a wrong current key changes nothing
        assert_eq!(s.set_encryption("nope", Some(pw("two"))).unwrap_err().kind, ErrorKind::WrongKey);
        assert_eq!(count(&open_conn(&path, Some(&pw("one"))).unwrap()), 3);

        // change key
        s.set_encryption("one", Some(pw("two"))).unwrap();
        assert_eq!(kind_of(open_conn(&path, Some(&pw("one")))), ErrorKind::WrongKey);
        let c = open_conn(&path, Some(&pw("two"))).unwrap();
        assert_eq!(count(&c), 3);
        assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
        drop(c);

        // removing needs the current key too
        assert_eq!(s.set_encryption("", None).unwrap_err().kind, ErrorKind::WrongKey);
        assert_eq!(file_kind(&path), FileKind::Encrypted);

        // encrypted -> plain; the live session still works
        assert!(!s.set_encryption("two", None).unwrap().encrypted);
        assert_eq!(file_kind(&path), FileKind::Plain);
        assert_eq!(s.with_conn(|c| Ok(count(c))).unwrap(), 3);

        // refuses while changes are pending
        s.with_conn(|c| c.execute_batch("SAVEPOINT querybook; INSERT INTO t VALUES (4);").map_err(sql_err)).unwrap();
        assert!(s.has_pending());
        // a reloaded window learns about them from the session info
        assert!(s.info().pending);
        assert_eq!(s.set_encryption("", Some(pw("x"))).unwrap_err().kind, ErrorKind::Invalid);
    }

    /// A raw key is checked as hex, in any case.
    #[test]
    fn current_raw_key_ignores_case() {
        let raw = "2DD29CA851E7B56E4697B0E1F08507293D761A05CE4D1B628663F411A8086D99";
        let s = Session::new(Some(tmp_dir("raw-current").join("r.db")));
        s.connect(Some(KeyInput::RawHex(raw.into()))).unwrap();
        assert_eq!(s.set_encryption("2dd29ca8", None).unwrap_err().kind, ErrorKind::WrongKey);
        assert!(!s.set_encryption(&format!(" {} ", raw.to_lowercase()), None).unwrap().encrypted);
    }

    /// The column filter's "not equal": status 1,2,3,5,6,8,8 without the 8s is 5 rows.
    #[test]
    fn not_equal_filter_excludes_value() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t(status INTEGER); INSERT INTO t VALUES (1),(2),(3),(5),(6),(8),(8);").unwrap();
        for filter in ["!=8", "<>8", "<> 8"] {
            let (sql, params) = sql::count_rows("t", &[("status".into(), filter.into())]);
            assert_eq!(query(&conn, &sql, &params).unwrap().rows[0][0], Cell::Int("5".into()), "{filter}");
        }
    }

    /// Opens a file made by another SQLCipher 4 tool (DB4S, sqlcipher CLI):
    /// `QB_INTEROP_DB=path QB_INTEROP_KEY=pw cargo test -p querybook -- --ignored`
    #[test]
    #[ignore]
    fn opens_external_sqlcipher4_file() {
        let path = PathBuf::from(std::env::var("QB_INTEROP_DB").expect("set QB_INTEROP_DB"));
        let key = pw(&std::env::var("QB_INTEROP_KEY").expect("set QB_INTEROP_KEY"));
        assert_eq!(file_kind(&path), FileKind::Encrypted);
        let rs = query(&open_conn(&path, Some(&key)).unwrap(), "SELECT name FROM sqlite_master", &[]).unwrap();
        assert!(!rs.rows.is_empty());
    }

    /// SQL-editor scripts never autocommit: writes wait for Write Changes.
    #[test]
    fn scripts_wait_for_write_changes() {
        let path = tmp_dir("pending").join("p.db");
        let s = Session::new(Some(path.clone()));
        s.connect(None).unwrap();
        let run = |sql: &str| s.with_conn(|c| Ok(exec_script(c, sql))).unwrap();

        // Reads don't open the savepoint.
        let out = run("SELECT 1; PRAGMA user_version;");
        assert!(out.error.is_none() && !out.in_txn && !s.has_pending());

        // Writes do, and another connection can't see them yet.
        let out = run("CREATE TABLE t(x); INSERT INTO t VALUES (1);");
        assert!(out.error.is_none() && out.in_txn && s.has_pending());
        let other = open_conn(&path, None).unwrap();
        let tables = |c: &Connection| c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 't'", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(tables(&other), 0);

        // VACUUM can't join the pending changes; SQLite refuses instead of committing them.
        let out = run("VACUUM");
        assert!(out.error.is_some() && s.has_pending());

        // Write Changes (Ctrl+S, or Save in the close prompt).
        s.write_pending().unwrap();
        assert!(!s.has_pending());
        assert_eq!(tables(&other), 1);
        assert_eq!(count(&other), 1);

        // With nothing pending, VACUUM runs directly and writing is a no-op.
        let out = run("VACUUM");
        assert!(out.error.is_none() && !out.in_txn);
        s.write_pending().unwrap();
    }

    /// Import SQL: an exported script's own BEGIN … COMMIT doesn't write the file.
    #[test]
    fn imported_scripts_wait_for_write_changes() {
        let path = tmp_dir("import").join("i.db");
        let s = Session::new(Some(path.clone()));
        s.connect(None).unwrap();
        let import = |sql: &str| s.exec_import(sql).unwrap();
        let other = open_conn(&path, None).unwrap();
        let rows = |c: &Connection| c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 't'", [], |r| r.get::<_, i64>(0)).unwrap();

        let script = "BEGIN TRANSACTION;\nPRAGMA defer_foreign_keys = ON;\nCREATE TABLE t(x);\nINSERT INTO t VALUES (1);\nCOMMIT;";
        let out = import(script);
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(out.statements, 5);
        assert!(out.in_txn && s.has_pending());
        assert_eq!(rows(&other), 0);

        // A second import while changes are pending joins them instead of failing on BEGIN.
        let out = import("BEGIN; INSERT INTO t VALUES (2); END;");
        assert!(out.error.is_none() && out.in_txn);
        s.write_pending().unwrap();
        assert_eq!(rows(&other), 1);
        assert_eq!(count(&other), 2);

        // A script may only change this database's tables and rows.
        let refused = |sql: &str, what: &str| {
            let err = import(sql).error.unwrap_or_default();
            assert!(err.contains(&format!("Import SQL doesn't run {what}")), "{sql}: {err}");
        };
        // ATTACH is turned down by the authorizer as it's prepared, before the keyword check.
        refused("INSERT INTO t VALUES (9); ATTACH DATABASE 'x.db' AS a;", "ATTACH.");
        refused("ROLLBACK", "ROLLBACK statements");
        refused("VACUUM", "VACUUM statements");
        refused("PRAGMA journal_mode = DELETE", "PRAGMA journal_mode");
        refused("PRAGMA rekey = 'x'", "PRAGMA rekey");
        refused("SELECT load_extension('x')", "load_extension()");
        // The refused statements left the pending row (9) alone, and nothing reached the file.
        assert!(s.has_pending());
        assert_eq!(count(&other), 2);
        s.write_pending().unwrap();
        assert_eq!(count(&other), 3);

        // The SQL editor still runs a typed COMMIT as written.
        let out = s.with_conn(|c| Ok(exec_script(c, "BEGIN; INSERT INTO t VALUES (3); COMMIT;"))).unwrap();
        assert!(out.error.is_none() && !out.in_txn);
        assert_eq!(count(&other), 4);
        // …and isn't held to the import's limits.
        let out = s.exec_script("PRAGMA journal_mode").unwrap();
        assert!(out.error.is_none(), "{:?}", out.error);
    }

    #[test]
    fn gateway_keeps_big_integers_and_reports_script_errors() {
        let conn = Connection::open_in_memory().unwrap();
        let out = exec_script(&conn, "CREATE TABLE t(id INTEGER PRIMARY KEY, v); INSERT INTO t VALUES (9007199254740993, 'a'); SELECT * FROM t; SELECT nope;");
        assert_eq!(out.statements, 3);
        assert_eq!(out.affected, 1);
        assert!(out.error.as_deref().unwrap().starts_with("Statement 4:"));
        let rs = out.result.unwrap();
        assert_eq!(rs.rows[0][0], Cell::Int("9007199254740993".into()));
        // The script's writes wait in the pending savepoint; write them.
        assert!(out.in_txn);
        conn.execute_batch(sql::WRITE_CHANGES).unwrap();

        let key = rs.rows[0][0].clone();
        let done = execute(&conn, "UPDATE t SET v = ? WHERE _rowid_ = ?", &[Cell::Text("b".into()), key]).unwrap();
        assert_eq!(done.affected, 1);
        assert!(!done.in_txn);
        let rs = query(&conn, "SELECT v, 1.0, x'00ff' FROM t", &[]).unwrap();
        assert_eq!(rs.rows[0], vec![Cell::Text("b".into()), Cell::Real("1.0".into()), Cell::Blob(2)]);
    }
}
