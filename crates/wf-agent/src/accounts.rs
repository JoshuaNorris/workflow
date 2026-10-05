//! Which Claude account a folder belongs to, read from the accounts file.
//!
//! The machine already has one source of truth for this:
//! `~/.claude-accounts/accounts.json`, written by the `claude-account` skill,
//! which says what each account is called, where its config directory is, and
//! which folders are pinned to which. This reads it and never writes it — a
//! second list kept here would drift from the first, and the file is correct
//! today.
//!
//! **The same resolution the shell wrapper uses**, so a project gets the account
//! `claude` would have given it in a terminal: the longest bound folder that
//! contains it, else the file's default, else `personal`. A file that is missing
//! or will not parse is no accounts at all, and everything then behaves as it
//! did before this existed — the environment decides.
//!
//! **One trap, and the reason [`env_for`] exists.** The account whose config
//! directory is the CLI's own default (`~/.claude`) must be run with
//! `CLAUDE_CONFIG_DIR` *unset*, never set to that path: set, the CLI looks for
//! its global config *inside* the directory instead of beside it, finds none,
//! and starts a fresh empty one — losing the project history and approvals of
//! the real file. The skill that owns the file learned this the hard way.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The account a folder falls back to when the file does not even name a
/// default.
pub const FALLBACK: &str = "personal";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Account {
    pub id: String,
    pub config_dir: PathBuf,
}

/// What the file says.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Registry {
    default: Option<String>,
    accounts: Vec<Account>,
    /// Folder (as written) → account id.
    bindings: Vec<(String, String)>,
}

/// How a launched program's environment must be changed to run as an account.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Env {
    /// `CLAUDE_CONFIG_DIR` set to this directory.
    Set(PathBuf),
    /// `CLAUDE_CONFIG_DIR` removed: the default account.
    Unset,
}

impl Registry {
    /// The machine's file, if there is one and it reads.
    pub fn load() -> Option<Registry> {
        Registry::load_from(&default_path()?)
    }

    pub fn load_from(path: &Path) -> Option<Registry> {
        let text = std::fs::read_to_string(path).ok()?;
        Registry::parse(&text)
    }

    /// PowerShell writes a byte-order mark at the front of the file, which a
    /// JSON parser rightly refuses.
    pub fn parse(text: &str) -> Option<Registry> {
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let text_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let accounts = value
            .get("accounts")?
            .as_array()?
            .iter()
            .filter_map(|a| {
                Some(Account {
                    id: text_of(a, "id")?,
                    config_dir: PathBuf::from(text_of(a, "configDir")?),
                })
            })
            .collect();
        let bindings = value
            .get("bindings")
            .and_then(Value::as_array)
            .map(|all| {
                all.iter()
                    .filter_map(|b| Some((text_of(b, "path")?, text_of(b, "id")?)))
                    .collect()
            })
            .unwrap_or_default();
        Some(Registry {
            default: text_of(&value, "default"),
            accounts,
            bindings,
        })
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// The account id for a folder: the longest binding that contains it, else
    /// the default.
    pub fn resolve(&self, folder: &str) -> String {
        let at = key(folder);
        self.bindings
            .iter()
            .filter(|(bound, _)| contains(&key(bound), &at))
            .max_by_key(|(bound, _)| key(bound).len())
            .map(|(_, id)| id.clone())
            .or_else(|| self.default.clone())
            .unwrap_or_else(|| FALLBACK.to_string())
    }
}

/// Where the file is: `.claude-accounts/accounts.json` in the home directory.
pub fn default_path() -> Option<PathBuf> {
    Some(
        crate::trust::home_dir()?
            .join(".claude-accounts")
            .join("accounts.json"),
    )
}

/// What to do to a launched program's environment to run as `account`.
pub fn env_for(account: &Account) -> Env {
    match crate::trust::home_dir() {
        Some(home)
            if key(&home.join(".claude").to_string_lossy())
                == key(&account.config_dir.to_string_lossy()) =>
        {
            Env::Unset
        }
        _ => Env::Set(account.config_dir.clone()),
    }
}

/// The CLI's global config for an account: inside its directory for a custom
/// one, beside `~/.claude` for the default — the same split the trap above is
/// about.
pub fn config_file_of(account: &Account) -> PathBuf {
    match (env_for(account), crate::trust::home_dir()) {
        (Env::Unset, Some(home)) => home.join(".claude.json"),
        _ => account.config_dir.join(".claude.json"),
    }
}

/// A folder spelled one way: slashes levelled, no trailing one, and lower-cased
/// on Windows, where the file system does not tell the difference.
fn key(path: &str) -> String {
    let text = path.replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// Whether `inner` is `outer` or sits beneath it — by whole path segments, so
/// `/code/app2` is not inside `/code/app`.
fn contains(outer: &str, inner: &str) -> bool {
    inner == outer
        || inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{
        "default": "personal",
        "accounts": [
            {"id": "titan", "email": "a@b", "configDir": "C:\\Users\\Josh\\.claude"},
            {"id": "personal", "email": "c@d", "configDir": "C:\\Users\\Josh\\.claude-accounts\\personal"},
            {"id": "merger", "email": "e@f", "configDir": "C:\\Users\\Josh\\.claude-accounts\\merger"}
        ],
        "bindings": [
            {"path": "C:\\Users\\Josh\\Mendix\\Titan Time", "id": "titan"},
            {"path": "C:\\Users\\Josh\\Desktop\\merger-app", "id": "merger"},
            {"path": "C:\\Users\\Josh\\Mendix\\Titan Time\\tests", "id": "personal"}
        ]
    }"#;

    fn registry() -> Registry {
        Registry::parse(FILE).expect("parses")
    }

    #[test]
    fn a_folder_under_a_bound_one_gets_its_account() {
        let r = registry();
        assert_eq!(r.resolve(r"C:\Users\Josh\Mendix\Titan Time\main"), "titan");
        assert_eq!(r.resolve(r"C:\Users\Josh\Desktop\merger-app"), "merger");
        assert_eq!(r.resolve("C:/Users/Josh/Desktop/merger-app/"), "merger");
    }

    #[test]
    fn the_longest_binding_wins() {
        assert_eq!(
            registry().resolve(r"C:\Users\Josh\Mendix\Titan Time\tests\one"),
            "personal"
        );
    }

    #[test]
    fn a_folder_nothing_binds_gets_the_default() {
        assert_eq!(
            registry().resolve(r"C:\Users\Josh\Desktop\new-thing"),
            "personal"
        );
    }

    #[test]
    fn a_sibling_that_shares_a_prefix_is_not_inside() {
        assert_eq!(
            registry().resolve(r"C:\Users\Josh\Desktop\merger-app-two"),
            "personal"
        );
    }

    #[test]
    fn the_byte_order_mark_powershell_writes_is_forgiven() {
        assert!(Registry::parse(&format!("\u{feff}{FILE}")).is_some());
    }

    #[test]
    fn a_file_that_will_not_parse_is_no_accounts() {
        assert!(Registry::parse("not json").is_none());
        assert!(Registry::parse("{}").is_none());
    }

    #[test]
    fn a_file_with_no_default_falls_back_to_personal() {
        let r = Registry::parse(r#"{"accounts": []}"#).unwrap();
        assert_eq!(r.resolve("/anywhere"), FALLBACK);
    }

    #[test]
    fn accounts_are_found_by_id() {
        let r = registry();
        assert!(r.account("merger").is_some());
        assert!(r.account("nobody").is_none());
        assert_eq!(r.accounts().len(), 3);
    }

    #[test]
    fn the_default_directory_is_run_with_the_variable_unset_not_set_to_it() {
        let Some(home) = crate::trust::home_dir() else {
            return;
        };
        let default = Account {
            id: "titan".into(),
            config_dir: home.join(".claude"),
        };
        assert_eq!(env_for(&default), Env::Unset);
        assert_eq!(config_file_of(&default), home.join(".claude.json"));

        let other = Account {
            id: "merger".into(),
            config_dir: home.join(".claude-accounts").join("merger"),
        };
        assert_eq!(env_for(&other), Env::Set(other.config_dir.clone()));
        assert_eq!(
            config_file_of(&other),
            other.config_dir.join(".claude.json")
        );
    }
}
