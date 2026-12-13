//! SavedPasswordsDialog — SQLCipher passwords Querybook tries by itself (Settings ›
//! Saved Passwords…).
//!
//! Each password has keywords; opening an encrypted file whose name contains one
//! tries it first (see `shared::vault`). Add, edit and delete them here, and share
//! the list with the team as JSON (Import… / Export…). Each change is one backend call
//! that re-reads `passwords.json` first (`src-tauri/src/vault.rs`), so changes made in
//! another window meanwhile are kept.
//!
//! Author: Keval Thumar

use leptos::prelude::*;
use leptos::task::spawn_local;
use shared::vault::SavedKey;
use shared::KeyInput;

use super::saved_passwords_dialog_view::saved_passwords_dialog_view;
use crate::database::database_structure::DatabaseService;
use crate::shared::services::toast_service::ToastService;
use crate::support::support_structure::SupportService;

// Keval Thumar
#[component]
pub fn SavedPasswordsDialog() -> impl IntoView {
    let support = expect_context::<SupportService>();
    let toast = expect_context::<ToastService>();
    let open = support.passwords_open;

    let entries = RwSignal::new(Vec::<SavedKey>::new());
    // The Add / Edit form: open, and the name of the entry it edits (None = a new one).
    let form_open = RwSignal::new(false);
    let editing = RwSignal::new(None::<String>);
    let name = RwSignal::new(String::new());
    let keywords = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let raw_key = RwSignal::new(false);
    let show = RwSignal::new(false);
    let form_error = RwSignal::new(None::<String>);

    // Re-read on open: another window may have changed the list.
    Effect::new(move |_| {
        if open.get() {
            form_open.set(false);
            spawn_local(async move { entries.set(DatabaseService::vault_load(toast).await.entries) });
        }
    });

    let fill_form = move |e: Option<SavedKey>| {
        editing.set(e.as_ref().map(|e| e.name.clone()));
        name.set(e.as_ref().map(|e| e.name.clone()).unwrap_or_default());
        keywords.set(e.as_ref().map(|e| e.keywords.join(", ")).unwrap_or_default());
        let (secret, raw) = match e.map(|e| e.key) {
            Some(KeyInput::Passphrase(p)) => (p, false),
            Some(KeyInput::RawHex(h)) => (h, true),
            None => (String::new(), false),
        };
        password.set(secret);
        raw_key.set(raw);
        show.set(false);
        form_error.set(None);
        form_open.set(true);
    };

    let on_add = Callback::new(move |_: ()| fill_form(None));
    let on_edit = Callback::new(move |i: usize| {
        if let Some(e) = entries.with_untracked(|l| l.get(i).cloned()) {
            fill_form(Some(e));
        }
    });
    let on_delete = Callback::new(move |i: usize| {
        let Some(gone) = entries.with_untracked(|l| l.get(i).map(|e| e.name.clone())) else { return };
        spawn_local(async move {
            if let Some(vault) = DatabaseService::vault_delete(&gone, toast).await {
                entries.set(vault.entries);
                form_open.set(false);
                toast.success(&format!("Deleted “{gone}”."));
            }
        });
    });
    let on_form_save = Callback::new(move |_: ()| {
        let secret = password.get_untracked();
        let entry = SavedKey {
            name: name.get_untracked().trim().to_string(),
            key: if raw_key.get_untracked() { KeyInput::RawHex(secret.trim().to_string()) } else { KeyInput::Passphrase(secret) },
            keywords: keywords.get_untracked().split(',').map(str::trim).filter(|k| !k.is_empty()).map(String::from).collect(),
        };
        if let Err(message) = entry.validate() {
            return form_error.set(Some(message));
        }
        // The backend checks the name is free (names identify entries when a list is imported).
        spawn_local(async move {
            match DatabaseService::vault_put(editing.get_untracked().as_deref(), &entry).await {
                Ok(vault) => {
                    entries.set(vault.entries);
                    form_open.set(false);
                    toast.success(&format!("Saved “{}”.", entry.name));
                }
                Err(e) => form_error.set(Some(e.message)),
            }
        });
    });
    let on_form_cancel = Callback::new(move |_: ()| form_open.set(false));
    let on_import = Callback::new(move |_: ()| {
        spawn_local(async move {
            if let Some(outcome) = DatabaseService::vault_import(toast).await {
                entries.set(outcome.vault.entries);
                form_open.set(false);
                toast.success(&format!("Imported: {} new, {} updated.", outcome.added, outcome.updated));
            }
        });
    });
    let on_export = Callback::new(move |_: ()| spawn_local(DatabaseService::vault_export(toast)));
    let on_close = Callback::new(move |_: ()| open.set(false));

    saved_passwords_dialog_view(
        open,
        entries.into(),
        form_open.into(),
        editing.into(),
        name,
        keywords,
        password,
        raw_key,
        show,
        form_error.into(),
        on_add,
        on_edit,
        on_delete,
        on_form_save,
        on_form_cancel,
        on_import,
        on_export,
        on_close,
    )
}
