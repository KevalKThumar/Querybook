//! Saved passwords: SQLCipher keys the user keeps, each with keywords that pick
//! it for a file by name. Pure logic only; the backend stores the list
//! (`src-tauri/src/vault.rs`) and the UI tries the picks with `connect`.

use serde::{Deserialize, Serialize};

use crate::KeyInput;

/// Version of the saved / exported JSON.
pub const VERSION: u32 = 1;
/// A keyword picks an entry when the file name contains it at least this closely.
pub const MIN_SCORE: f32 = 0.9;
/// Each try is one SQLCipher key derivation (a fraction of a second), so a long
/// list can't stall opening a file.
pub const MAX_TRIES: usize = 5;

/// One saved password.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedKey {
    pub name: String,
    pub key: KeyInput,
    pub keywords: Vec<String>,
}

// Written by hand so `{:?}` never puts a password in a log or crash report.
impl std::fmt::Debug for SavedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedKey").field("name", &self.name).field("keywords", &self.keywords).finish_non_exhaustive()
    }
}

impl SavedKey {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Give the password a name.".into());
        }
        if !self.keywords.iter().any(|k| !normalize(k).is_empty()) {
            return Err(format!("Add at least one keyword to “{}”.", self.name.trim()));
        }
        self.key.validate().map_err(|e| format!("“{}”: {e}", self.name.trim()))
    }
}

/// The saved list, as stored and as exported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vault {
    pub version: u32,
    pub entries: Vec<SavedKey>,
}

impl Default for Vault {
    fn default() -> Self {
        Self { version: VERSION, entries: Vec::new() }
    }
}

impl Vault {
    /// What an imported (or hand-edited) file must satisfy.
    pub fn check(&self) -> Result<(), String> {
        if self.version > VERSION {
            return Err("This file was made by a newer Querybook. Update Querybook to import it.".into());
        }
        self.entries.iter().try_for_each(SavedKey::validate)
    }
}

/// What an import did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportOutcome {
    pub vault: Vault,
    pub added: usize,
    pub updated: usize,
}

/// Extensions any database may have: "Remember" files a password under the file's name
/// instead, or every encrypted `.db` would try it first.
const GENERIC_EXTENSIONS: [&str; 5] = ["db", "db3", "sqlite", "sqlite3", "sqlcipher"];

/// Entries are told apart by name, ignoring case and outer spaces.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Lowercase letters and digits only: `OrderJournal_2.sqlite` → `orderjournal2sqlite`.
fn normalize(s: &str) -> Vec<char> {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How closely `name` contains `keyword`, from 0 to 1: the fewest edits that turn the
/// keyword into some part of the name, over the keyword's length. Case, dots, dashes
/// and spaces don't count, so a keyword under 10 characters needs an exact match.
pub fn score(keyword: &str, name: &str) -> f32 {
    let (k, n) = (normalize(keyword), normalize(name));
    if k.is_empty() {
        return 0.0;
    }
    // Sellers' edit distance: the match may start and end anywhere in the name, so the
    // first row is free and the answer is the best cell of the last row.
    let mut prev = vec![0; n.len() + 1];
    for (i, kc) in k.iter().enumerate() {
        let mut cur = vec![i + 1; n.len() + 1];
        for (j, nc) in n.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(kc != nc)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    let edits = prev.into_iter().min().unwrap_or(k.len());
    // Division (not 1 − edits/len) so 9/10 lands exactly on MIN_SCORE.
    (k.len() - edits) as f32 / k.len() as f32
}

/// The saved keys to try for `file_name`, best first: entries with a keyword the name
/// contains at ≥ [`MIN_SCORE`], ranked by score and then keyword length (longer is more
/// specific). Each password once, at most [`MAX_TRIES`].
pub fn candidates<'a>(entries: &'a [SavedKey], file_name: &str) -> Vec<&'a SavedKey> {
    let mut hits: Vec<(f32, usize, &SavedKey)> = entries
        .iter()
        .filter_map(|e| {
            e.keywords
                .iter()
                .map(|k| (score(k, file_name), normalize(k).len()))
                .filter(|(s, _)| *s >= MIN_SCORE)
                .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                .map(|(s, len)| (s, len, e))
        })
        .collect();
    // Stable: equal matches keep the list's order.
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut out: Vec<&SavedKey> = Vec::new();
    for (_, _, e) in hits {
        if !out.iter().any(|o| o.key == e.key) {
            out.push(e);
        }
    }
    out.truncate(MAX_TRIES);
    out
}

fn add_keywords(into: &mut Vec<String>, more: impl IntoIterator<Item = String>) {
    for k in more {
        let k = k.trim();
        if !normalize(k).is_empty() && !into.iter().any(|x| normalize(x) == normalize(k)) {
            into.push(k.to_string());
        }
    }
}

/// Add `incoming` to `entries`. An entry with the same name (ignoring case) takes the
/// incoming password and gains its keywords; the rest are appended. Returns (added, updated);
/// an entry that ends up unchanged isn't counted.
pub fn merge(entries: &mut Vec<SavedKey>, incoming: Vec<SavedKey>) -> (usize, usize) {
    let (mut added, mut updated) = (0, 0);
    for new in incoming {
        match entries.iter_mut().find(|e| same_name(&e.name, &new.name)) {
            Some(e) => {
                let before = e.clone();
                e.key = new.key;
                add_keywords(&mut e.keywords, new.keywords);
                updated += usize::from(*e != before);
            }
            None => {
                entries.push(new);
                added += 1;
            }
        }
    }
    (added, updated)
}

/// Add `entry`, or replace the one named `previous` (an edit; if it's gone, the entry is
/// added). Names stay unique.
pub fn put(entries: &mut Vec<SavedKey>, previous: Option<&str>, entry: SavedKey) -> Result<(), String> {
    entry.validate()?;
    let at = previous.and_then(|p| entries.iter().position(|e| same_name(&e.name, p)));
    if entries.iter().enumerate().any(|(i, e)| Some(i) != at && same_name(&e.name, &entry.name)) {
        return Err(format!("There's already a password named “{}”.", entry.name.trim()));
    }
    match at {
        Some(i) => entries[i] = entry,
        None => entries.push(entry),
    }
    Ok(())
}

/// Remove the entry named `name`, if it's still there.
pub fn delete(entries: &mut Vec<SavedKey>, name: &str) {
    entries.retain(|e| !same_name(&e.name, name));
}

/// The keyword "Remember" saves a password under: the file's extension, or its name when
/// the extension is a generic one (`.db`, `.sqlite`, …) or missing.
pub fn remember_keyword(file_name: &str) -> String {
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !normalize(ext).is_empty() => {
            if GENERIC_EXTENSIONS.iter().any(|g| ext.eq_ignore_ascii_case(g)) { stem } else { ext }.to_string()
        }
        _ => file_name.to_string(),
    }
}

/// What "Remember" covers, for the UI: ".Orders files", or names containing "Warehouse".
pub fn remember_label(file_name: &str) -> String {
    let keyword = remember_keyword(file_name);
    if file_name.ends_with(&format!(".{keyword}")) {
        format!(".{keyword} files")
    } else {
        format!("names containing “{keyword}”")
    }
}

/// Keep `key` for files like `file_name`: the entry that already holds this password
/// gains the keyword; otherwise a new entry named after the keyword is added.
pub fn remember(entries: &mut Vec<SavedKey>, key: KeyInput, file_name: &str) {
    let keyword = remember_keyword(file_name);
    match entries.iter_mut().find(|e| e.key == key) {
        Some(e) => add_keywords(&mut e.keywords, [keyword]),
        None => {
            // A new entry named after the keyword; "Shoplog 2" if another one has that name.
            let name = (1..)
                .map(|n| if n == 1 { keyword.clone() } else { format!("{keyword} {n}") })
                .find(|n| !entries.iter().any(|e| same_name(&e.name, n)))
                .unwrap_or_else(|| keyword.clone());
            entries.push(SavedKey { name, key, keywords: vec![keyword] });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, pass: &str, keywords: &[&str]) -> SavedKey {
        SavedKey {
            name: name.into(),
            key: KeyInput::Passphrase(pass.into()),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
        }
    }

    fn team() -> Vec<SavedKey> {
        vec![
            entry("StockManager", "k1", &["StockManager", "Warehouse"]),
            entry("OrderJournal", "k2", &["OrderJournal", "Shoplog"]),
            entry("Orders", "k1", &["Orders", "Shoplog"]),
            entry("POS", "k3", &["Checkout", "POS"]),
        ]
    }

    fn picks(file: &str) -> Vec<String> {
        candidates(&team(), file).iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn score_is_a_fuzzy_contains() {
        assert_eq!(score("Shoplog", "3fa9c0.Shoplog"), 1.0);
        assert_eq!(score("OrderJournal", "OrderJournalEncrypted.sqlite"), 1.0);
        assert_eq!(score("order journal", "ORDER-JOURNAL.db"), 1.0);
        // One typo in 12 characters is still ≥ 90 %; in 6 it isn't.
        assert!(score("OrderJournal", "orderjournl_export.db") >= MIN_SCORE);
        assert!(score("Orders", "ordrs.db") < MIN_SCORE);
        // Exactly one edit in ten sits on the line.
        assert!(score("abcdefghij", "abcdefghiX") >= MIN_SCORE);
        assert!(score("StockManager", "OrderJournal.db") < MIN_SCORE);
        assert!(score("POS", "export.db") < MIN_SCORE);
        assert_eq!(score("", "anything"), 0.0);
        assert_eq!(score("--", "anything"), 0.0);
    }

    #[test]
    fn candidates_rank_and_dedupe() {
        assert_eq!(picks("a1b2.StockManager"), ["StockManager"]);
        assert_eq!(picks("a1b2.Checkout"), ["POS"]);
        assert_eq!(picks("Warehouse.sqlite"), ["StockManager"]);
        // Both apps write .Shoplog files; each password is tried.
        assert_eq!(picks("a1b2.Shoplog"), ["OrderJournal", "Orders"]);
        // Orders shares StockManager's password: tried once, under the better match.
        assert_eq!(picks("StockManager-Orders.db"), ["StockManager"]);
        assert!(picks("export.db").is_empty());
        // The longer (more specific) keyword wins a tie.
        let list = vec![entry("short", "a", &["shop"]), entry("long", "b", &["shoplog"])];
        let names: Vec<_> = candidates(&list, "x.shoplog").iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["long", "short"]);
    }

    #[test]
    fn candidates_are_capped() {
        let many: Vec<_> = (0..9).map(|i| entry(&format!("e{i}"), &format!("p{i}"), &["db"])).collect();
        assert_eq!(candidates(&many, "x.db").len(), MAX_TRIES);
    }

    #[test]
    fn merge_updates_by_name_and_unions_keywords() {
        let mut list = team();
        let incoming = vec![
            entry("orders", "new", &["ORDERS", "Orders2"]),
            entry("Supplier", "k4", &["Supplier"]),
            entry("POS", "k3", &["pos"]),
        ];
        assert_eq!(merge(&mut list, incoming), (1, 1));
        let v = list.iter().find(|e| e.name == "Orders").unwrap();
        assert_eq!(v.key, KeyInput::Passphrase("new".into()));
        assert_eq!(v.keywords, ["Orders", "Shoplog", "Orders2"]);
        assert_eq!(list.len(), 5);
    }

    #[test]
    fn remember_joins_the_entry_with_that_password() {
        let mut list = team();
        remember(&mut list, KeyInput::Passphrase("k2".into()), "x.OJExport");
        assert_eq!(list[1].keywords, ["OrderJournal", "Shoplog", "OJExport"]);
        remember(&mut list, KeyInput::Passphrase("other".into()), "a.enc");
        assert_eq!(list.last().unwrap().name, "enc");
        assert_eq!(remember_keyword("noext"), "noext");
        assert_eq!(remember_keyword(".hidden"), ".hidden");
        assert_eq!(remember_label("a1.Orders"), ".Orders files");
        assert_eq!(remember_label("noext"), "names containing “noext”");
    }

    #[test]
    fn remember_skips_generic_extensions() {
        assert_eq!(remember_keyword("Warehouse.sqlite"), "Warehouse");
        assert_eq!(remember_keyword("export.DB"), "export");
        assert_eq!(remember_keyword("x.sqlcipher"), "x");
        assert_eq!(remember_label("Warehouse.sqlite"), "names containing “Warehouse”");
        let mut list = Vec::new();
        remember(&mut list, KeyInput::Passphrase("p".into()), "Warehouse.sqlite");
        assert_eq!(list[0].keywords, ["Warehouse"]);
    }

    #[test]
    fn remember_keeps_names_unique() {
        let mut list = vec![entry("Shoplog", "a", &["Shoplog"]), entry("shoplog 2", "b", &["x"])];
        remember(&mut list, KeyInput::Passphrase("c".into()), "1.Shoplog");
        assert_eq!(list[2].name, "Shoplog 3");
        assert_eq!(list[2].keywords, ["Shoplog"]);
    }

    #[test]
    fn put_adds_edits_and_keeps_names_unique() {
        let mut list = team();
        // An edit replaces in place, even when the name's case changes.
        put(&mut list, Some("orders"), entry("ORDERS", "v2", &["Orders"])).unwrap();
        assert_eq!((list[2].name.as_str(), list.len()), ("ORDERS", 4));
        // Taking another entry's name is refused; nothing changes.
        assert!(put(&mut list, Some("POS"), entry("orderjournal", "x", &["k"])).is_err());
        assert!(put(&mut list, None, entry("POS ", "x", &["k"])).is_err());
        assert_eq!(list[3].name, "POS");
        // Editing an entry another window deleted adds it back.
        put(&mut list, Some("Gone"), entry("Gone", "g", &["g"])).unwrap();
        assert_eq!(list.len(), 5);
        assert!(put(&mut list, None, entry("Bad", "", &["k"])).is_err());
        delete(&mut list, " gone");
        delete(&mut list, "missing");
        assert_eq!(list.len(), 4);
    }

    #[test]
    fn check_and_debug_keep_passwords_safe() {
        assert!(Vault { version: VERSION, entries: team() }.check().is_ok());
        assert!(Vault { version: VERSION + 1, entries: vec![] }.check().is_err());
        assert!(entry(" ", "p", &["k"]).validate().is_err());
        assert!(entry("n", "p", &[" "]).validate().is_err());
        assert!(entry("n", "", &["k"]).validate().is_err());
        let shown = format!("{:?}", entry("Orders", "quote-me", &["Orders"]));
        assert!(!shown.contains("quote-me") && shown.contains("Orders"));
    }
}
