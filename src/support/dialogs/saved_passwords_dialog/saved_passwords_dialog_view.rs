//! Template for the Saved Passwords dialog.
//!
//! Author: Keval Thumar

use leptos::prelude::*;
use shared::vault::SavedKey;

use crate::shared::dialogs::dialog_shell::dialog_shell_component::DialogShell;

#[allow(clippy::too_many_arguments)]
pub fn saved_passwords_dialog_view(
    open: RwSignal<bool>,
    entries: Signal<Vec<SavedKey>>,
    form_open: Signal<bool>,
    editing: Signal<Option<String>>,
    name: RwSignal<String>,
    keywords: RwSignal<String>,
    password: RwSignal<String>,
    raw_key: RwSignal<bool>,
    show: RwSignal<bool>,
    form_error: Signal<Option<String>>,
    on_add: Callback<()>,
    on_edit: Callback<usize>,
    on_delete: Callback<usize>,
    on_form_save: Callback<()>,
    on_form_cancel: Callback<()>,
    on_import: Callback<()>,
    on_export: Callback<()>,
    on_close: Callback<()>,
) -> impl IntoView {
    let on_enter = move |ev: web_sys::KeyboardEvent| {
        if ev.key() == "Enter" {
            on_form_save.run(());
        }
    };
    let list = move || {
        view! {
            <Show
                when=move || entries.with(|e| !e.is_empty())
                fallback=|| view! { <div class="passwords-empty">"No saved passwords yet. Add one, or import your team's file."</div> }
            >
                <div class="passwords-list">
                    <For
                        each={move || entries.get().into_iter().enumerate().collect::<Vec<_>>()}
                        key=|(i, e)| (*i, e.name.clone(), e.keywords.clone())
                        children=move |(i, e)| view! {
                            <div class="passwords-item d-flex align-items-center gap-2" title="Edit" on:click=move |_| on_edit.run(i)>
                                <i class="bi bi-key"></i>
                                <span class="passwords-name text-truncate">{e.name.clone()}</span>
                                <span class="passwords-keywords text-truncate flex-grow-1">{e.keywords.join(", ")}</span>
                                <span class="passwords-dots">"••••••"</span>
                                <button
                                    class="icon-btn passwords-delete"
                                    title="Delete password"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        on_delete.run(i);
                                    }
                                >
                                    <i class="bi bi-trash"></i>
                                </button>
                            </div>
                        }
                    />
                </div>
            </Show>
        }
    };
    view! {
        <DialogShell open on_close=on_close class="shell-dialog--wide">
            <div class="shell-header">"Saved Passwords"</div>
            <div class="shell-body passwords-body">
                <p class="settings-hint">
                    "When an encrypted file's name or extension contains a keyword, Querybook tries that password first. "
                    "The list is saved unencrypted on this computer, readable only by your user. "
                    "Exported files hold the passwords in plain text."
                </p>
                <Show when=move || form_open.get() fallback=list>
                    {
                        let first = NodeRef::<leptos::html::Input>::new();
                        first.on_load(|el| {
                            let _ = el.focus();
                        });
                        view! {
                            <div class="passwords-form">
                                <div class="settings-title">{move || if editing.with(Option::is_some) { "Edit password" } else { "Add a password" }}</div>
                                <label class="form-label passwords-label">"Name"</label>
                                <input
                                    node_ref=first
                                    class="form-control form-control-sm mb-2"
                                    placeholder="Orders"
                                    // Typed exactly: macOS would capitalize or "correct" names and keywords (spellcheck off stops autocorrect).
                                    spellcheck="false"
                                    autocomplete="off"
                                    autocapitalize="off"
                                    prop:value=move || name.get()
                                    on:input=move |ev| name.set(event_target_value(&ev))
                                    on:keydown=on_enter
                                />
                                <label class="form-label passwords-label">"Keywords, separated by commas (matched in the file name and extension)"</label>
                                <input
                                    class="form-control form-control-sm mb-2"
                                    placeholder="Orders, Shoplog"
                                    spellcheck="false"
                                    autocomplete="off"
                                    autocapitalize="off"
                                    prop:value=move || keywords.get()
                                    on:input=move |ev| keywords.set(event_target_value(&ev))
                                    on:keydown=on_enter
                                />
                                <label class="form-label passwords-label">"Password"</label>
                                <div class="input-group input-group-sm mb-2">
                                    <input
                                        class="form-control"
                                        type=move || if show.get() { "text" } else { "password" }
                                        autocomplete="off"
                                        placeholder=move || if raw_key.get() { "64 hex characters" } else { "" }
                                        prop:value=move || password.get()
                                        on:input=move |ev| password.set(event_target_value(&ev))
                                        on:keydown=on_enter
                                    />
                                    <button
                                        class="btn btn-outline-secondary"
                                        title=move || if show.get() { "Hide password" } else { "Show password" }
                                        on:click=move |_| show.update(|s| *s = !*s)
                                    >
                                        <i class=move || if show.get() { "bi bi-eye-slash" } else { "bi bi-eye" }></i>
                                    </button>
                                    <select
                                        class="form-select passwords-key-type"
                                        on:change=move |ev| raw_key.set(event_target_value(&ev) == "raw")
                                    >
                                        <option value="passphrase" selected=move || !raw_key.get()>"Passphrase"</option>
                                        <option value="raw" selected=move || raw_key.get()>"Raw key"</option>
                                    </select>
                                </div>
                                <Show when=move || form_error.get().is_some() fallback=|| ()>
                                    <div class="alert alert-danger py-2 px-3 mb-2 small">{move || form_error.get().unwrap_or_default()}</div>
                                </Show>
                                <div class="d-flex justify-content-end gap-2">
                                    <button class="btn btn-sm btn-outline-secondary" on:click=move |_| on_form_cancel.run(())>"Cancel"</button>
                                    <button class="btn btn-sm btn-primary" on:click=move |_| on_form_save.run(())>"Save"</button>
                                </div>
                            </div>
                        }
                    }
                </Show>
            </div>
            <div class="shell-footer">
                <button class="btn btn-sm btn-outline-secondary" on:click=move |_| on_import.run(())>
                    <i class="bi bi-box-arrow-in-down"></i>" Import…"
                </button>
                <button
                    class="btn btn-sm btn-outline-secondary me-auto"
                    disabled=move || entries.with(|e| e.is_empty())
                    on:click=move |_| on_export.run(())
                >
                    <i class="bi bi-box-arrow-up"></i>" Export…"
                </button>
                <button class="btn btn-sm btn-outline-secondary" disabled=move || form_open.get() on:click=move |_| on_add.run(())>
                    <i class="bi bi-plus-lg"></i>" Add Password"
                </button>
                <button class="btn btn-sm btn-primary" on:click=move |_| on_close.run(())>"Done"</button>
            </div>
        </DialogShell>
    }
}
