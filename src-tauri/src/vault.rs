//! Saved passwords: the list in `passwords.json` in the app's settings folder
//! (`~/Library/Application Support/com.kevalthumar.querybook` on macOS,
//! `%APPDATA%\com.kevalthumar.querybook` on Windows, `~/.config/com.kevalthumar.querybook`
//! on Linux), plus its JSON export and import. Matching lives in `shared::vault`;
//! the UI tries the picks with `connect`.
//!
//! Plain JSON, by the user's choice over a keychain: written through a temp file and,
//! on macOS and Linux, readable only by the user (0600). On Windows the user's profile
//! permissions protect it. Nothing here logs a password or quotes one in an error.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use shared::vault::{self, ImportOutcome, SavedKey, VERSION, Vault, merge};
use shared::{ErrorKind, KeyInput};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::applog::{self, now_secs};
use crate::db::{invalid, io_err};
use crate::{Res, picked_path, save_path};

/// Largest file Import reads; a real list is a few KB.
const MAX_IMPORT: u64 = 1024 * 1024;

fn list_path(app: &AppHandle) -> Res<PathBuf> {
    app.path().app_config_dir().map(|d| d.join("passwords.json")).map_err(io_err)
}

/// The saved list; a missing file is an empty list.
fn load(path: &Path) -> Res<Vault> {
    match fs::read(path) {
        Ok(bytes) => parse(&bytes).map_err(|e| {
            invalid(format!(
                "Your saved passwords can't be read. {} Your next change keeps that file aside and starts a new list.",
                e.message
            ))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vault::default()),
        Err(e) => Err(io_err(e)),
    }
}

/// A saved or imported list, checked. serde's messages can quote the bad value (a
/// password), so only the position is reported.
fn parse(bytes: &[u8]) -> Res<Vault> {
    let vault: Vault = serde_json::from_slice(bytes).map_err(|e| {
        invalid(format!("Not a Querybook passwords file (line {}, column {}).", e.line(), e.column()))
    })?;
    vault.check().map_err(invalid)?;
    Ok(vault)
}

/// Write `vault` to `path` through a temp file, so a crash mid-write leaves the old list.
fn write(path: &Path, vault: &Vault) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    let tmp = path.with_extension("json.tmp");
    // The mode applies only to a new file, so never reuse a leftover one.
    let _ = fs::remove_file(&tmp);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let body = serde_json::to_vec_pretty(vault).map_err(|e| invalid(e.to_string()))?;
    opts.open(&tmp).and_then(|mut f| f.write_all(&body)).map_err(io_err)?;
    fs::rename(&tmp, path).map_err(io_err)
}

/// Change the saved list: read it, apply `change`, write it, all under one lock, so two
/// windows (or a window and an import) never overwrite each other's changes. A list that
/// no longer reads (hand-edited, damaged) is moved aside, not lost, and a new one starts.
fn update<T>(path: &Path, change: impl FnOnce(&mut Vec<SavedKey>) -> Result<T, String>) -> Res<(Vault, T)> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut vault = match load(path) {
        Err(e) if e.kind == ErrorKind::Invalid => {
            fs::rename(path, path.with_extension(format!("unreadable-{}.json", now_secs()))).map_err(io_err)?;
            applog::warn("passwords: an unreadable passwords file was moved aside");
            Vault::default()
        }
        other => other?,
    };
    let out = change(&mut vault.entries).map_err(invalid)?;
    vault.version = VERSION;
    vault.check().map_err(invalid)?;
    write(path, &vault)?;
    Ok((vault, out))
}

#[tauri::command]
pub async fn vault_load(app: AppHandle) -> Res<Vault> {
    load(&list_path(&app)?)
}

/// Add `entry`, or replace the one named `previous` (Settings › Saved Passwords).
#[tauri::command]
pub async fn vault_put(app: AppHandle, previous: Option<String>, entry: SavedKey) -> Res<Vault> {
    Ok(update(&list_path(&app)?, |list| vault::put(list, previous.as_deref(), entry))?.0)
}

#[tauri::command]
pub async fn vault_delete(app: AppHandle, name: String) -> Res<Vault> {
    Ok(update(&list_path(&app)?, |list| {
        vault::delete(list, &name);
        Ok(())
    })?
    .0)
}

/// "Save this password" in the Unlock dialog, once `key` has opened `file`.
#[tauri::command]
pub async fn vault_remember(app: AppHandle, key: KeyInput, file: String) -> Res<Vault> {
    key.validate().map_err(invalid)?;
    Ok(update(&list_path(&app)?, |list| {
        vault::remember(list, key, &file);
        Ok(())
    })?
    .0)
}

/// Save the list where the user picks, to share with the team.
#[tauri::command]
pub async fn vault_export(app: AppHandle, window: WebviewWindow) -> Res<Option<String>> {
    let vault = load(&list_path(&app)?)?;
    let Some(out) = save_path(&app, &window, "querybook-passwords.json", ("Querybook passwords", &["json"]))? else {
        return Ok(None);
    };
    write(&out, &vault)?;
    Ok(Some(out.display().to_string()))
}

/// Merge a file the user picks into the list: an entry with the same name takes the
/// file's password and keywords; the others are added.
#[tauri::command]
pub async fn vault_import(app: AppHandle, window: WebviewWindow) -> Res<Option<ImportOutcome>> {
    let dialog = app.dialog().file().set_parent(&window);
    let picked = dialog.add_filter("Querybook passwords", &["json"]).add_filter("All files", &["*"]).blocking_pick_file();
    let Some(path) = picked_path(picked)? else { return Ok(None) };
    if fs::metadata(&path).map_err(io_err)?.len() > MAX_IMPORT {
        return Err(invalid("That file is too big to be a passwords list."));
    }
    let incoming = parse(&fs::read(&path).map_err(io_err)?)?;
    let (vault, (added, updated)) = update(&list_path(&app)?, |list| Ok(merge(list, incoming.entries)))?;
    Ok(Some(ImportOutcome { vault, added, updated }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::tmp_dir;

    fn sample() -> Vault {
        Vault {
            entries: vec![SavedKey {
                name: "Orders".into(),
                key: KeyInput::Passphrase("p1".into()),
                keywords: vec!["Orders".into(), "Shoplog".into()],
            }],
            ..Vault::default()
        }
    }

    #[test]
    fn round_trip_and_owner_only() {
        let file = tmp_dir("vault-rt").join("passwords.json");
        assert_eq!(load(&file).unwrap(), Vault::default());
        write(&file, &sample()).unwrap();
        assert_eq!(load(&file).unwrap(), sample());
        // The KeyInput wire form, so a file written by hand or by a teammate reads back.
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains(r#""mode": "Passphrase""#) && text.contains(r#""version": 1"#));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn bad_files_are_rejected_without_quoting_them() {
        let wrong_type = br#"{"version":1,"entries":[{"name":"x","key":"quote-me","keywords":["x"]}]}"#;
        let e = parse(wrong_type).unwrap_err();
        assert!(!e.message.contains("quote-me"), "{}", e.message);
        let newer = br#"{"version":99,"entries":[]}"#;
        assert!(parse(newer).unwrap_err().message.contains("newer Querybook"));
        let no_keyword = br#"{"version":1,"entries":[{"name":"x","key":{"mode":"Passphrase","value":"p"},"keywords":[]}]}"#;
        assert!(parse(no_keyword).is_err());
    }

    #[test]
    fn a_damaged_list_is_kept_aside_and_the_change_goes_ahead() {
        let dir = tmp_dir("vault-aside");
        let file = dir.join("passwords.json");
        fs::write(&file, "{ hand-edited, broken").unwrap();
        // Reading it says it's the saved list that's damaged, not an imported file.
        assert!(load(&file).unwrap_err().message.starts_with("Your saved passwords can't be read."));
        // An import (or any change) moves it aside instead of failing.
        let (vault, counts) = update(&file, |list| Ok(merge(list, sample().entries))).unwrap();
        assert_eq!((vault, counts), (sample(), (1, 0)));
        assert_eq!(load(&file).unwrap(), sample());
        let aside = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains("unreadable"));
        assert!(aside);
    }

    #[test]
    fn each_change_starts_from_the_list_on_disk() {
        let file = tmp_dir("vault-update").join("passwords.json");
        let entry = |name: &str| SavedKey { name: name.into(), key: KeyInput::Passphrase("p".into()), keywords: vec!["k".into()] };
        // Two windows' changes in turn: the second doesn't drop the first.
        update(&file, |list| vault::put(list, None, entry("From window A"))).unwrap();
        update(&file, |list| vault::put(list, None, entry("From window B"))).unwrap();
        let names: Vec<_> = load(&file).unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["From window A", "From window B"]);
        // A refused change writes nothing.
        assert!(update(&file, |list| vault::put(list, None, entry("from window a"))).is_err());
        update(&file, |list| {
            vault::delete(list, "From window A");
            Ok(())
        })
        .unwrap();
        assert_eq!(load(&file).unwrap().entries.len(), 1);
    }
}
