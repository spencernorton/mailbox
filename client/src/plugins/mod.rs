//! Simple, slim, extensible plugin and extension framework for Mailbox.
//!
//! Plugins come in two flavours that share the same [`Plugin`] trait:
//! - **Built-in plugins** compiled into Mailbox
//!   ([`auto_unsubscribe::AutoUnsubscribePlugin`],
//!   [`meetings::MeetingLinksPlugin`] and [`packages::PackagesPlugin`]) with
//!   zero startup overhead.
//! - **External plugins** discovered from
//!   `~/.config/penguin-mail/plugins/<folder>/plugin.toml`, which can contribute
//!   unified sidebar drop folders, thread actions, meeting providers for the
//!   event editor, declarative Preferences settings, and JSON-over-stdio
//!   scripts that run in the bubblewrap sandbox skills use
//!   ([`crate::assistant::sources::skills::sandbox`]), without recompiling
//!   Mailbox.
//!
//! Nothing here touches GTK; every host effect is returned as a declarative
//! [`PluginHostAction`] so plugins stay easy to test, audit, and compose.

pub mod auto_unsubscribe;
pub mod external;
pub mod meetings;
pub mod packages;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{Account, AccountId, Label, LabelKind, MailSet, Target};
use mailrs_sync::{MovedFrom, PluginMailbox};

use crate::settings::{PluginConfig, Settings};

/// Where a plugin originates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginKind {
    BuiltIn,
    External {
        dir: PathBuf,
        /// The folder's own name under the plugins folder, which what the
        /// person agreed to belongs to. Unlike `dir`, Nix does not change it
        /// on every update.
        folder: String,
        /// The manifest lets its scripts reach the internet.
        network: bool,
        /// A folder or an action names a script.
        scripts: bool,
    },
}

/// Static identity metadata for a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub icon: String,
    pub kind: PluginKind,
    pub default_enabled: bool,
}

impl PluginMeta {
    /// An external plugin's folder name; `None` built in.
    pub fn folder(&self) -> Option<&str> {
        match &self.kind {
            PluginKind::External { folder, .. } => Some(folder),
            PluginKind::BuiltIn => None,
        }
    }
}

/// A declarative Preferences control rendered automatically under
/// Preferences → Plugins for any built-in or external plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginSettingKind {
    Bool {
        default: bool,
    },
    Choice {
        default: String,
        /// `(stored_value, display_label)` pairs.
        options: Vec<(String, String)>,
    },
    Text {
        default: String,
        placeholder: String,
    },
}

/// One declarative setting belonging to a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSettingSpec {
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: PluginSettingKind,
}

/// A unified, cross-account sidebar folder contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFolderContribution {
    pub mailbox: PluginMailbox,
    /// When true and `mailbox.linked_folder` is set, per-account folders with
    /// that name are hidden from account subtrees so only this single unified
    /// folder appears in the main view.
    pub hide_linked_account_folders: bool,
}

/// A thread/conversation menu action contributed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginActionContribution {
    pub plugin_id: String,
    pub action_id: String,
    pub label: String,
    pub icon: String,
}

/// A video call a plugin offers in the event editor's Meeting row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMeetingProvider {
    pub plugin_id: String,
    pub id: String,
    pub name: String,
    pub link: MeetingLink,
}

impl PluginMeetingProvider {
    /// This provider as `offered`, what the enabled plugins offer now,
    /// lists it: `None` once its plugin is off, else with the network
    /// agreement and settings it has now.
    pub fn current(&self, offered: Vec<PluginMeetingProvider>) -> Option<PluginMeetingProvider> {
        offered
            .into_iter()
            .find(|now| now.plugin_id == self.plugin_id && now.id == self.id)
    }
}

/// Where a meeting provider's link comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeetingLink {
    /// A checked https link from a setting.
    Fixed(String),
    /// An external plugin's script that makes a link for the event.
    Command {
        plugin_dir: PathBuf,
        command: String,
        network: bool,
        settings: BTreeMap<String, String>,
    },
}

/// What to do with a message after Mailbox finishes a local auto-unsubscribe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalAfterAction {
    Archive,
    Trash,
    Keep,
}

impl LocalAfterAction {
    pub fn parse(value: &str) -> Self {
        match value {
            "trash" => Self::Trash,
            "keep" => Self::Keep,
            _ => Self::Archive,
        }
    }
}

/// Context passed into [`Plugin::on_drop`] and [`Plugin::on_action`].
#[derive(Debug, Clone)]
pub struct PluginDropInput {
    pub folder_id: String,
    pub targets: Vec<Target>,
    pub accounts: Vec<(Account, Vec<Label>)>,
    pub config: PluginConfig,
}

/// One external plugin script to run on some conversations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalCommand {
    pub plugin_id: String,
    pub folder_id: String,
    pub plugin_dir: PathBuf,
    pub command: String,
    /// The action's id when a menu item started it, `None` for a drop.
    pub action_id: Option<String>,
    pub network: bool,
    pub targets: Vec<Target>,
}

/// Declarative host actions emitted by a plugin and executed by `MainWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginHostAction {
    /// Move targets belonging to `account_id` into one of its server folders.
    MoveToAccountFolder {
        account_id: AccountId,
        folder_id: String,
        folder_name: String,
        targets: Vec<Target>,
    },
    /// Run Mailbox's built-in cross-account auto-unsubscribe ladder locally.
    RunLocalUnsubscribe {
        targets: Vec<Target>,
        after: LocalAfterAction,
    },
    /// Execute an external plugin script in the sandbox (JSON stdin -> JSON stdout).
    RunExternalCommand(ExternalCommand),
    /// Upsert one item per target directly into `plugin_items` storage.
    RecordItem {
        plugin_id: String,
        folder_id: String,
        targets: Vec<Target>,
        status: String,
        summary: String,
        detail_url: Option<String>,
    },
    /// Surface a brief status toast to the user.
    Toast(String),
}

/// The common contract implemented by every built-in and external plugin.
pub trait Plugin {
    fn meta(&self) -> PluginMeta;

    fn settings_schema(&self) -> Vec<PluginSettingSpec> {
        Vec::new()
    }

    fn folders(&self, _config: &PluginConfig) -> Vec<PluginFolderContribution> {
        Vec::new()
    }

    fn actions(&self, _config: &PluginConfig) -> Vec<PluginActionContribution> {
        Vec::new()
    }

    fn meeting_providers(&self, _config: &PluginConfig) -> Vec<PluginMeetingProvider> {
        Vec::new()
    }

    fn on_drop(&self, _input: &PluginDropInput) -> Vec<PluginHostAction> {
        Vec::new()
    }

    fn on_action(&self, _action_id: &str, _input: &PluginDropInput) -> Vec<PluginHostAction> {
        Vec::new()
    }
}

/// What the enabled plugins add to the window, read once per sidebar
/// refresh, and once as the event editor opens.
#[derive(Debug, Clone, Default)]
pub struct Contributions {
    pub folders: Vec<PluginMailbox>,
    /// Lower-cased per-account folder names hidden because an enabled plugin
    /// unifies them into a single main-view folder.
    pub hidden_account_folders: HashSet<String>,
    pub actions: Vec<PluginActionContribution>,
    pub meetings: Vec<PluginMeetingProvider>,
}

/// Holds every registered built-in and discovered external plugin, each with
/// the meta it gave when it was registered. The language is chosen before
/// the registry is built and changes only with a restart, so the translated
/// names stay right.
pub struct PluginRegistry {
    plugins: Vec<(PluginMeta, Box<dyn Plugin>)>,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginRegistry {
    /// Builds the default registry containing built-in plugins plus any valid
    /// external manifests found under `~/.config/penguin-mail/plugins/`.
    pub fn new() -> Self {
        Self::with_external_dir(&external::own_folder())
    }

    /// Builds a registry reading external manifests from `dir` (used by tests).
    pub fn with_external_dir(dir: &std::path::Path) -> Self {
        let (unsubscribe, meetings, packages) = (
            auto_unsubscribe::AutoUnsubscribePlugin,
            meetings::MeetingLinksPlugin,
            packages::PackagesPlugin,
        );
        let mut registry = Self {
            plugins: vec![
                (unsubscribe.meta(), Box::new(unsubscribe)),
                (meetings.meta(), Box::new(meetings)),
                (packages.meta(), Box::new(packages)),
            ],
        };
        registry.add_external(dir);
        registry
    }

    /// Re-scans the user's external plugins folder without restarting Mailbox.
    pub fn reload_external(&mut self) {
        self.reload_external_from(&external::own_folder());
    }

    pub fn reload_external_from(&mut self, dir: &std::path::Path) {
        self.plugins
            .retain(|(meta, _)| matches!(meta.kind, PluginKind::BuiltIn));
        self.add_external(dir);
    }

    fn add_external(&mut self, dir: &std::path::Path) {
        let found: Vec<_> = external::discover(dir)
            .into_iter()
            .map(|ext| (ext.meta(), ext))
            .collect();
        let ids: Vec<String> = found.iter().map(|(meta, _)| meta.id.clone()).collect();
        for (meta, ext) in found {
            // The switch and the saved settings, tokens included, belong to
            // the id, so no folder may take them over from another.
            if ids.iter().filter(|id| **id == meta.id).count() > 1 {
                tracing::warn!(id = %meta.id, kind = ?meta.kind, "skipping plugins that share an id");
                continue;
            }
            if self.meta(&meta.id).is_some() {
                tracing::warn!(id = %meta.id, "skipping a plugin whose id is taken");
                continue;
            }
            self.plugins.push((meta, Box::new(ext)));
        }
    }

    fn meta(&self, id: &str) -> Option<&PluginMeta> {
        self.plugins
            .iter()
            .map(|(meta, _)| meta)
            .find(|meta| meta.id == id)
    }

    /// Every registered plugin (enabled and disabled), in stable order.
    pub fn all(&self) -> impl Iterator<Item = (&PluginMeta, &dyn Plugin)> {
        self.plugins
            .iter()
            .map(|(meta, plugin)| (meta, plugin.as_ref()))
    }

    /// Finds a registered plugin by its stable id.
    pub fn get(&self, id: &str) -> Option<&dyn Plugin> {
        self.all()
            .find(|(meta, _)| meta.id == id)
            .map(|(_, plugin)| plugin)
    }

    /// Saved configuration for `id`, or empty defaults. Every reader comes
    /// through here, so a config saved for another plugin that had the id
    /// reads as none: off, no network agreement, no values.
    pub fn config_for(&self, id: &str, settings: &Settings) -> PluginConfig {
        let folder = self.meta(id).and_then(PluginMeta::folder);
        settings
            .plugins
            .get(id)
            .filter(|cfg| cfg.belongs_to(folder))
            .cloned()
            .unwrap_or_default()
    }

    /// The `settings` a script of `id` gets in its payload.
    pub fn script_settings(&self, id: &str, settings: &Settings) -> BTreeMap<String, String> {
        self.get(id)
            .map(|plugin| shown_settings(&plugin.settings_schema(), &self.config_for(id, settings)))
            .unwrap_or_default()
    }

    /// Whether `id` is currently enabled under `settings`.
    pub fn is_enabled(&self, id: &str, settings: &Settings) -> bool {
        let Some(meta) = self.meta(id) else {
            return false;
        };
        let config = self.config_for(id, settings);
        // Turning a plugin on agrees to the network only if it asked then.
        if matches!(meta.kind, PluginKind::External { network: true, .. }) && !config.network {
            return false;
        }
        config.enabled.unwrap_or(meta.default_enabled)
    }

    /// The folders, hidden account folders and menu actions of every
    /// enabled plugin.
    pub fn contributions(&self, settings: &Settings) -> Contributions {
        let mut out = Contributions::default();
        for (meta, plugin) in &self.plugins {
            if !self.is_enabled(&meta.id, settings) {
                continue;
            }
            let config = self.config_for(&meta.id, settings);
            for folder in plugin.folders(&config) {
                if folder.hide_linked_account_folders
                    && let Some(name) = folder.mailbox.linked_folder.as_deref().map(str::trim)
                    && !name.is_empty()
                {
                    out.hidden_account_folders.insert(name.to_ascii_lowercase());
                }
                out.folders.push(folder.mailbox);
            }
            out.actions.extend(plugin.actions(&config));
            out.meetings.extend(plugin.meeting_providers(&config));
        }
        out
    }

    /// Plans host actions when `targets` are dropped onto a plugin folder.
    pub fn plan_drop(
        &self,
        plugin_id: &str,
        folder_id: &str,
        targets: Vec<Target>,
        accounts: Vec<(Account, Vec<Label>)>,
        settings: &Settings,
    ) -> Vec<PluginHostAction> {
        if targets.is_empty() || !self.is_enabled(plugin_id, settings) {
            return Vec::new();
        }
        let Some(plugin) = self.get(plugin_id) else {
            return Vec::new();
        };
        let input = PluginDropInput {
            folder_id: folder_id.to_string(),
            targets,
            accounts,
            config: self.config_for(plugin_id, settings),
        };
        plugin.on_drop(&input)
    }

    /// Plans host actions when a user activates a plugin thread action.
    pub fn plan_action(
        &self,
        plugin_id: &str,
        action_id: &str,
        targets: Vec<Target>,
        accounts: Vec<(Account, Vec<Label>)>,
        settings: &Settings,
    ) -> Vec<PluginHostAction> {
        if targets.is_empty() || !self.is_enabled(plugin_id, settings) {
            return Vec::new();
        }
        let Some(plugin) = self.get(plugin_id) else {
            return Vec::new();
        };
        let input = PluginDropInput {
            folder_id: String::new(),
            targets,
            accounts,
            config: self.config_for(plugin_id, settings),
        };
        plugin.on_action(action_id, &input)
    }
}

/// Every setting `schema` declares, as Preferences shows it: the person's
/// value, else the default, so a script sees what the person sees.
pub fn shown_settings(
    schema: &[PluginSettingSpec],
    config: &PluginConfig,
) -> BTreeMap<String, String> {
    schema
        .iter()
        .map(|spec| {
            let set = config.values.get(&spec.key);
            let value = match &spec.kind {
                PluginSettingKind::Bool { default } => {
                    set.cloned().unwrap_or_else(|| default.to_string())
                }
                // Preferences shows the first option for a value it does not offer.
                PluginSettingKind::Choice { default, options } => {
                    let current = set.unwrap_or(default);
                    options
                        .iter()
                        .find(|(value, _)| value == current)
                        .or(options.first())
                        .map(|(value, _)| value.clone())
                        .unwrap_or_default()
                }
                PluginSettingKind::Text { default, .. } => set.unwrap_or(default).clone(),
            };
            (spec.key.clone(), value)
        })
        .collect()
}

/// The account's own folder or label called `name`, in any ASCII case.
pub fn find_user_folder<'a>(labels: &'a [Label], name: &str) -> Option<&'a Label> {
    labels
        .iter()
        .find(|label| label.kind == LabelKind::User && label.name.eq_ignore_ascii_case(name))
}

/// Targets grouped by account in account order. Each group whose account has
/// a user folder named `name` becomes a move; the other groups come back
/// unmoved.
pub fn move_by_name(
    targets: &[Target],
    accounts: &[(Account, Vec<Label>)],
    name: &str,
) -> (Vec<PluginHostAction>, Vec<(AccountId, Vec<Target>)>) {
    let mut by_account: BTreeMap<AccountId, Vec<Target>> = BTreeMap::new();
    for target in targets {
        by_account
            .entry(target.account_id)
            .or_default()
            .push(target.clone());
    }
    let mut moves = Vec::new();
    let mut unmoved = Vec::new();
    for (account_id, targets) in by_account {
        let folder = accounts
            .iter()
            .find(|(account, _)| account.id == account_id)
            .and_then(|(_, labels)| find_user_folder(labels, name));
        match folder {
            Some(label) => moves.push(PluginHostAction::MoveToAccountFolder {
                account_id,
                folder_id: label.id.clone(),
                folder_name: label.name.clone(),
                targets,
            }),
            None => unmoved.push((account_id, targets)),
        }
    }
    (moves, unmoved)
}

/// Where mail a smart folder listing `name` shows sits: each account's own
/// folder of that name, the one [`move_by_name`] moves into. A move on a
/// folder account then carries only a conversation's messages there.
pub fn named_from(accounts: &[(Account, Vec<Label>)], name: &str) -> MovedFrom {
    accounts
        .iter()
        .filter_map(|(account, labels)| {
            let label = find_user_folder(labels, name)?;
            Some(MovedFrom::one(
                account.id,
                MailSet::Mailbox(label.id.clone()),
            ))
        })
        .fold(MovedFrom::nowhere(), MovedFrom::and)
}

/// The toast for mail dropped from `account`, which has no folder called
/// `folder`.
pub fn missing_folder(account: &Account, folder: &str) -> PluginHostAction {
    PluginHostAction::Toast(fill(
        &gettext("{account} has no “{folder}” folder"),
        &[("account", &account.email), ("folder", folder)],
    ))
}

/// Leaves out the folders each account hides, such as an IMAP folder nobody
/// subscribes to. A folder listed by name never shows those, so mail routed
/// by name must not land in one. `hidden` gives an account's hidden label
/// ids.
pub fn without_hidden(
    mut accounts: Vec<(Account, Vec<Label>)>,
    hidden: impl Fn(AccountId) -> BTreeSet<String>,
) -> Vec<(Account, Vec<Label>)> {
    for (account, labels) in &mut accounts {
        let hidden = hidden(account.id);
        labels.retain(|label| !hidden.contains(&label.id));
    }
    accounts
}

#[cfg(test)]
mod tests {
    use mailrs_domain::{AccountState, Provider};

    use super::*;

    #[test]
    fn contributions_follow_enabled_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        assert!(registry.is_enabled(auto_unsubscribe::ID, &settings));
        let on = registry.contributions(&settings);
        let ids: Vec<&str> = on.folders.iter().map(|f| f.plugin_id.as_str()).collect();
        assert_eq!(ids, [auto_unsubscribe::ID, packages::ID]);
        assert_eq!(on.folders[0].name, "Auto-Unsubscribe");
        assert!(on.folders[0].accepts_drop && !on.folders[0].page);
        assert!(on.folders[1].page && !on.folders[1].accepts_drop);
        assert_eq!(
            on.hidden_account_folders,
            HashSet::from(["unsubscribe queue".to_string()])
        );
        assert_eq!(on.actions.len(), 1);

        settings.plugins.insert(
            auto_unsubscribe::ID.into(),
            PluginConfig {
                enabled: Some(false),
                ..Default::default()
            },
        );
        assert!(!registry.is_enabled(auto_unsubscribe::ID, &settings));
        let off = registry.contributions(&settings);
        let ids: Vec<&str> = off.folders.iter().map(|f| f.plugin_id.as_str()).collect();
        assert_eq!(ids, [packages::ID]);
        assert!(off.hidden_account_folders.is_empty());
        assert!(off.actions.is_empty());
    }

    /// Turning a plugin on agrees to the network it asked for then, so an
    /// update that asks for it later leaves the plugin off until the person
    /// turns it on again. An old settings file without the agreement still
    /// loads.
    #[test]
    fn a_plugin_that_asks_for_the_network_later_waits_to_be_turned_on_again() {
        use crate::settings::Change;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("files");
        let write = |network: bool| {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("plugin.toml"),
                format!(
                    "id = \"files\"\nname = \"Files\"\nnetwork = {network}\n\
                     [[folders]]\nid = \"queue\"\nname = \"Queue\"\n\
                     [[actions]]\nid = \"file\"\nlabel = \"File\"\nfolder_id = \"queue\"\n"
                ),
            )
            .unwrap();
        };
        let turn_on = |registry: &PluginRegistry, settings: &mut Settings| {
            let meta = registry.meta("files").unwrap();
            Change::PluginEnabled {
                id: "files".into(),
                enabled: true,
                network: matches!(meta.kind, PluginKind::External { network: true, .. }),
                folder: meta.folder().map(str::to_owned),
            }
            .apply_to(settings);
        };
        let files = |actions: &[PluginActionContribution]| {
            actions.iter().filter(|a| a.plugin_id == "files").count()
        };
        write(false);
        let mut registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings: Settings =
            toml::from_str("[plugins.files]\nenabled = true\nvalues = { url = \"x\" }\n").unwrap();
        assert!(registry.is_enabled("files", &settings));
        turn_on(&registry, &mut settings);
        assert_eq!(files(&registry.contributions(&settings).actions), 1);

        write(true);
        registry.reload_external_from(dir.path());
        assert!(!registry.is_enabled("files", &settings));
        let off = registry.contributions(&settings);
        assert_eq!(files(&off.actions), 0);
        assert!(!off.folders.iter().any(|f| f.plugin_id == "files"));

        turn_on(&registry, &mut settings);
        assert!(registry.is_enabled("files", &settings));
        assert_eq!(files(&registry.contributions(&settings).actions), 1);
    }

    /// Writes a plugin with the id `paperless` into the folder `folder`.
    fn write_paperless(folder: &std::path::Path, name: &str, network: bool) {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(
            folder.join("plugin.toml"),
            format!(
                "id = \"paperless\"\nname = \"{name}\"\nnetwork = {network}\n\
                 [[settings]]\nkey = \"token\"\nlabel = \"Token\"\n"
            ),
        )
        .unwrap();
    }

    /// Turns the registered `paperless` on and saves its token, as
    /// Preferences does.
    fn agree(registry: &PluginRegistry, settings: &mut Settings, token: Option<&str>) {
        use crate::settings::Change;
        let meta = registry.meta("paperless").unwrap();
        let folder = meta.folder().map(str::to_owned);
        Change::PluginEnabled {
            id: "paperless".into(),
            enabled: true,
            network: matches!(meta.kind, PluginKind::External { network: true, .. }),
            folder: folder.clone(),
        }
        .apply_to(settings);
        if let Some(token) = token {
            Change::PluginSetting {
                id: "paperless".into(),
                key: "token".into(),
                value: token.into(),
                folder,
            }
            .apply_to(settings);
        }
    }

    /// What the person agreed to belongs to the plugin's folder, so a
    /// different plugin that later takes the id starts off, without the
    /// network agreement and without the saved values, until it is turned
    /// on, which starts its config fresh.
    #[test]
    fn a_plugin_that_takes_an_enabled_plugins_id_starts_off_without_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (paperless, receipts) = (dir.path().join("paperless"), dir.path().join("receipts"));
        write_paperless(&paperless, "Paperless", true);
        let mut registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        agree(&registry, &mut settings, Some("demo-token"));
        assert!(registry.is_enabled("paperless", &settings));
        let agreed = settings.clone();

        // The folder replaced by another plugin with the same id.
        std::fs::remove_dir_all(&paperless).unwrap();
        write_paperless(&receipts, "A Receipt Helper", true);
        registry.reload_external_from(dir.path());
        assert_eq!(
            registry.meta("paperless").unwrap().folder(),
            Some("receipts")
        );
        assert!(!registry.is_enabled("paperless", &settings));
        assert_eq!(
            registry.config_for("paperless", &settings),
            PluginConfig::default()
        );

        // Turning the newcomer on starts its config fresh under its folder.
        agree(&registry, &mut settings, None);
        assert!(registry.is_enabled("paperless", &settings));
        assert_eq!(
            settings.plugins["paperless"],
            PluginConfig {
                enabled: Some(true),
                network: true,
                folder: Some("receipts".into()),
                ..Default::default()
            }
        );
        // So does changing one of its settings first.
        let mut settings = agreed.clone();
        crate::settings::Change::PluginSetting {
            id: "paperless".into(),
            key: "server".into(),
            value: "https://paperless.example".into(),
            folder: Some("receipts".into()),
        }
        .apply_to(&mut settings);
        assert!(!registry.is_enabled("paperless", &settings));
        assert_eq!(
            registry.config_for("paperless", &settings).values,
            BTreeMap::from([("server".into(), "https://paperless.example".into())])
        );

        // Installed beside the agreed one, both are skipped; once the agreed
        // one is removed, the other is not what the person agreed to.
        write_paperless(&paperless, "Paperless", true);
        registry.reload_external_from(dir.path());
        assert!(registry.meta("paperless").is_none());
        std::fs::remove_dir_all(&paperless).unwrap();
        registry.reload_external_from(dir.path());
        assert!(!registry.is_enabled("paperless", &agreed));
        assert!(registry.config_for("paperless", &agreed).values.is_empty());
        // Had the other been removed instead, the agreed one keeps it all.
        std::fs::remove_dir_all(&receipts).unwrap();
        write_paperless(&paperless, "Paperless", true);
        registry.reload_external_from(dir.path());
        assert!(registry.is_enabled("paperless", &agreed));
        assert_eq!(
            registry.config_for("paperless", &agreed).values["token"],
            "demo-token"
        );
    }

    /// The same folder keeps the agreement whatever it holds and wherever
    /// it links to, as Nix relinks it on every update; a built-in plugin
    /// has no folder and reads its config as it always did.
    #[cfg(unix)]
    #[test]
    fn a_plugins_own_folder_keeps_what_the_person_agreed_to() {
        let dir = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let (old, new) = (
            store.path().join("aaa-paperless"),
            store.path().join("bbb-paperless"),
        );
        write_paperless(&old, "Paperless", true);
        let link = dir.path().join("paperless");
        std::os::unix::fs::symlink(&old, &link).unwrap();
        let mut registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        agree(&registry, &mut settings, Some("demo-token"));

        // Edited in place.
        write_paperless(&old, "Paperless 2", true);
        registry.reload_external_from(dir.path());
        assert_eq!(registry.meta("paperless").unwrap().name, "Paperless 2");
        assert!(registry.is_enabled("paperless", &settings));
        // The same name linked to a new path.
        write_paperless(&new, "Paperless 3", true);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&new, &link).unwrap();
        registry.reload_external_from(dir.path());
        assert!(matches!(
            &registry.meta("paperless").unwrap().kind,
            PluginKind::External { dir, .. } if *dir == new.canonicalize().unwrap()
        ));
        assert!(registry.is_enabled("paperless", &settings));
        assert_eq!(
            registry.config_for("paperless", &settings).values["token"],
            "demo-token"
        );

        let mut settings = Settings::default();
        let unsubscribe = auto_unsubscribe::ID;
        settings.plugins.insert(
            unsubscribe.into(),
            PluginConfig {
                enabled: Some(false),
                values: BTreeMap::from([("mode".into(), "local".into())]),
                ..Default::default()
            },
        );
        assert!(!registry.is_enabled(unsubscribe, &settings));
        crate::settings::Change::PluginEnabled {
            id: unsubscribe.into(),
            enabled: true,
            network: false,
            folder: None,
        }
        .apply_to(&mut settings);
        assert!(registry.is_enabled(unsubscribe, &settings));
        assert_eq!(
            registry.config_for(unsubscribe, &settings).values["mode"],
            "local"
        );
    }

    /// Folder names that are not UTF-8 and differ only in those bytes are
    /// still two folders, so one cannot take over what the other was given.
    #[cfg(unix)]
    #[test]
    fn folders_whose_names_are_not_utf8_stay_apart() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let name = |bytes: &[u8]| dir.path().join(std::ffi::OsStr::from_bytes(bytes));
        write_paperless(&name(b"paperless-\xff"), "Paperless", true);
        let mut registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        agree(&registry, &mut settings, Some("demo-token"));
        assert!(registry.is_enabled("paperless", &settings));

        std::fs::remove_dir_all(name(b"paperless-\xff")).unwrap();
        write_paperless(&name(b"paperless-\xfe"), "A Receipt Helper", true);
        registry.reload_external_from(dir.path());
        assert!(!registry.is_enabled("paperless", &settings));
        assert!(
            registry
                .config_for("paperless", &settings)
                .values
                .is_empty()
        );
    }

    /// The released build saved a plugin's config with no folder name. It
    /// stays with the plugin that has the id now, and the next write stamps
    /// the folder, after which a newcomer with the id gets none of it.
    #[test]
    fn a_config_the_released_build_saved_is_kept_and_then_stamped() {
        let dir = tempfile::tempdir().unwrap();
        let paperless = dir.path().join("paperless");
        write_paperless(&paperless, "Paperless", false);
        let mut registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings: Settings = toml::from_str(
            "[plugins.paperless]\nenabled = true\nvalues = { token = \"demo-token\" }\n",
        )
        .unwrap();
        assert!(registry.is_enabled("paperless", &settings));
        assert_eq!(
            registry.config_for("paperless", &settings).values["token"],
            "demo-token"
        );

        crate::settings::Change::PluginSetting {
            id: "paperless".into(),
            key: "server".into(),
            value: "https://paperless.example".into(),
            folder: Some("paperless".into()),
        }
        .apply_to(&mut settings);
        let stored = &settings.plugins["paperless"];
        assert_eq!(stored.folder.as_deref(), Some("paperless"));
        assert_eq!(stored.enabled, Some(true));
        assert_eq!(stored.values["token"], "demo-token");
        assert!(registry.is_enabled("paperless", &settings));

        std::fs::remove_dir_all(&paperless).unwrap();
        write_paperless(&dir.path().join("receipts"), "A Receipt Helper", false);
        registry.reload_external_from(dir.path());
        assert!(!registry.is_enabled("paperless", &settings));
        assert!(
            registry
                .config_for("paperless", &settings)
                .values
                .is_empty()
        );
    }

    /// A second folder claiming an enabled plugin's id would inherit its
    /// switch and saved settings, so plugin folders sharing an id all stay
    /// out.
    #[test]
    fn plugins_that_share_an_id_are_all_skipped() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, id, name) in [("a", "dup", "A"), ("b", "dup", "B"), ("c", "own", "C")] {
            let folder = dir.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("plugin.toml"),
                format!("id = \"{id}\"\nname = \"{name}\"\n"),
            )
            .unwrap();
        }
        let registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        for id in ["dup", "own"] {
            settings.plugins.insert(
                id.into(),
                PluginConfig {
                    enabled: Some(true),
                    ..Default::default()
                },
            );
        }
        assert!(registry.get("dup").is_none());
        assert!(!registry.is_enabled("dup", &settings));
        assert!(registry.is_enabled("own", &settings));
    }

    /// The event editor keeps the providers it read as it opened, so
    /// picking one runs what the enabled plugins offer now: nothing once
    /// the plugin is off, and the settings it has now.
    #[test]
    fn a_meeting_provider_whose_plugin_went_off_makes_nothing() {
        use crate::settings::Change;
        let dir = tempfile::tempdir().unwrap();
        let jitsi = dir.path().join("jitsi");
        std::fs::create_dir_all(&jitsi).unwrap();
        std::fs::write(
            jitsi.join("plugin.toml"),
            "id = \"jitsi\"\nname = \"Jitsi\"\nnetwork = true\n\
             [[meeting_providers]]\nid = \"new-room\"\nname = \"New Jitsi Room\"\n\
             create_command = \"make.sh\"\n\
             [[settings]]\nkey = \"server\"\nlabel = \"Server\"\n",
        )
        .unwrap();
        std::fs::write(jitsi.join("make.sh"), "#!/bin/sh\n").unwrap();
        let registry = PluginRegistry::with_external_dir(dir.path());
        let mut settings = Settings::default();
        let switch = |settings: &mut Settings, enabled| {
            Change::PluginEnabled {
                id: "jitsi".into(),
                enabled,
                network: true,
                folder: Some("jitsi".into()),
            }
            .apply_to(settings)
        };
        let offered = |settings: &Settings| registry.contributions(settings).meetings;
        switch(&mut settings, true);
        let picked = offered(&settings)
            .into_iter()
            .find(|m| m.plugin_id == "jitsi")
            .unwrap();
        assert_eq!(picked.current(offered(&settings)), Some(picked.clone()));

        Change::PluginSetting {
            id: "jitsi".into(),
            key: "server".into(),
            value: "meet.example.org".into(),
            folder: Some("jitsi".into()),
        }
        .apply_to(&mut settings);
        assert!(matches!(
            picked.current(offered(&settings)),
            Some(PluginMeetingProvider {
                link: MeetingLink::Command { settings, .. },
                ..
            }) if settings.get("server").is_some_and(|server| server == "meet.example.org")
        ));

        switch(&mut settings, false);
        assert_eq!(picked.current(offered(&settings)), None);
    }

    /// A script gets every setting its manifest declares, as Preferences
    /// shows it: the person's value, else the default, so one left at its
    /// default is not missing. A config saved for another folder gives
    /// only defaults.
    #[test]
    fn a_script_gets_every_setting_with_its_default() {
        use crate::settings::Change;
        let dir = tempfile::tempdir().unwrap();
        let rooms = dir.path().join("rooms");
        std::fs::create_dir_all(&rooms).unwrap();
        std::fs::write(
            rooms.join("plugin.toml"),
            "id = \"rooms\"\nname = \"Rooms\"\n\
             [[meeting_providers]]\nid = \"new-room\"\nname = \"New Room\"\n\
             create_command = \"make.sh\"\n\
             [[settings]]\nkey = \"public\"\nlabel = \"Public\"\nkind = \"bool\"\ndefault = \"true\"\n\
             [[settings]]\nkey = \"size\"\nlabel = \"Size\"\nkind = \"choice\"\ndefault = \"large\"\n\
             options = [[\"small\", \"Small\"], [\"large\", \"Large\"]]\n\
             [[settings]]\nkey = \"server\"\nlabel = \"Server\"\ndefault = \"meet.example.org\"\n\
             [[settings]]\nkey = \"lobby\"\nlabel = \"Lobby\"\nkind = \"bool\"\n\
             [[settings]]\nkey = \"region\"\nlabel = \"Region\"\nkind = \"choice\"\n\
             options = [[\"eu\", \"Europe\"], [\"us\", \"Americas\"]]\n\
             [[settings]]\nkey = \"room\"\nlabel = \"Room\"\n",
        )
        .unwrap();
        std::fs::write(rooms.join("make.sh"), "#!/bin/sh\n").unwrap();
        let registry = PluginRegistry::with_external_dir(dir.path());
        let change = |settings: &mut Settings, key: &str, value: &str| {
            Change::PluginSetting {
                id: "rooms".into(),
                key: key.into(),
                value: value.into(),
                folder: Some("rooms".into()),
            }
            .apply_to(settings)
        };
        let mut settings = Settings::default();
        Change::PluginEnabled {
            id: "rooms".into(),
            enabled: true,
            network: false,
            folder: Some("rooms".into()),
        }
        .apply_to(&mut settings);
        // Both payloads: a drop or an action, and a meeting.
        let sent = |settings: &Settings| {
            let meeting = match &registry.contributions(settings).meetings[..] {
                [
                    PluginMeetingProvider {
                        link: MeetingLink::Command { settings, .. },
                        ..
                    },
                ] => settings.clone(),
                other => panic!("{other:?}"),
            };
            let script = registry.script_settings("rooms", settings);
            assert_eq!(script, meeting);
            script
        };
        let defaults: BTreeMap<String, String> = [
            ("public", "true"),
            ("size", "large"),
            ("server", "meet.example.org"),
            ("lobby", "false"),
            ("region", "eu"),
            ("room", ""),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
        assert_eq!(sent(&settings), defaults);

        change(&mut settings, "size", "small");
        change(&mut settings, "room", "standup");
        let mut changed = defaults.clone();
        changed.insert("size".into(), "small".into());
        changed.insert("room".into(), "standup".into());
        assert_eq!(sent(&settings), changed);

        let stranger: Settings = toml::from_str(
            "[plugins.rooms]\nenabled = true\nfolder = \"old-rooms\"\n\
             values = { size = \"small\", token = \"demo-token\" }\n",
        )
        .unwrap();
        assert_eq!(registry.script_settings("rooms", &stranger), defaults);
    }

    #[test]
    fn the_personal_link_is_offered_as_a_meeting() {
        let dir = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::with_external_dir(dir.path());
        let offered = |link: &str, enabled: Option<bool>| {
            let mut settings = Settings::default();
            settings.plugins.insert(
                meetings::ID.into(),
                PluginConfig {
                    enabled,
                    values: BTreeMap::from([(
                        meetings::SETTING_PERSONAL_LINK.to_string(),
                        link.to_string(),
                    )]),
                    ..Default::default()
                },
            );
            registry.contributions(&settings).meetings
        };
        assert_eq!(
            offered(" https://us02web.zoom.us/j/1 ", None),
            vec![PluginMeetingProvider {
                plugin_id: meetings::ID.into(),
                id: "personal".into(),
                name: "Zoom (personal link)".into(),
                link: MeetingLink::Fixed("https://us02web.zoom.us/j/1".into()),
            }]
        );
        assert_eq!(
            offered("https://rooms.example.org/ana", None)[0].name,
            "Meeting Link"
        );
        // Never the name of the account's own call on the same service.
        for (link, own) in [
            (
                "https://teams.microsoft.com/l/meetup-join/x",
                "Microsoft Teams",
            ),
            ("https://meet.google.com/abc-defg-hij", "Google Meet"),
        ] {
            assert_ne!(offered(link, None)[0].name, own, "{link}");
        }
        for link in ["http://zoom.us/j/1", "zoom.us/j/1", ""] {
            assert!(offered(link, None).is_empty(), "{link}");
        }
        assert!(offered("https://zoom.us/j/1", Some(false)).is_empty());
        assert!(
            registry
                .contributions(&Settings::default())
                .meetings
                .is_empty()
        );
    }

    fn account(id: AccountId) -> Account {
        Account {
            mail_off: false,
            id,
            email: format!("a{id}@example.com"),
            state: AccountState::Ok,
            provider: Provider::Imap,
            provider_name: None,
        }
    }

    fn label(account_id: AccountId, id: &str, name: &str, kind: LabelKind) -> Label {
        Label {
            account_id,
            id: id.into(),
            name: name.into(),
            kind,
            role: None,
            color: None,
        }
    }

    #[test]
    fn a_smart_folder_names_each_accounts_own_folder_as_where_its_mail_sits() {
        let accounts = vec![
            (
                account(1),
                vec![label(1, "nl-1", "Newsletters", LabelKind::User)],
            ),
            (
                account(2),
                vec![label(2, "nl-2", "newsletters", LabelKind::User)],
            ),
            (account(3), vec![label(3, "w", "Work", LabelKind::User)]),
        ];
        assert_eq!(
            named_from(&accounts, "Newsletters"),
            MovedFrom::one(1, MailSet::Mailbox("nl-1".into()))
                .and(MovedFrom::one(2, MailSet::Mailbox("nl-2".into())))
        );
        assert_eq!(named_from(&accounts, "Receipts"), MovedFrom::nowhere());
    }

    #[test]
    fn move_by_name_splits_by_account() {
        let accounts = vec![
            (
                account(1),
                vec![
                    label(1, "hidden-receipts", "Receipts", LabelKind::User),
                    label(1, "receipts-1", "Receipts", LabelKind::User),
                ],
            ),
            (
                account(2),
                vec![label(2, "receipts-2", "receipts", LabelKind::User)],
            ),
            (account(3), vec![]),
            (
                account(4),
                vec![label(4, "tag", "Receipts", LabelKind::Tag)],
            ),
        ];
        let accounts = without_hidden(accounts, |id| match id {
            1 => BTreeSet::from(["hidden-receipts".to_string()]),
            _ => BTreeSet::new(),
        });
        let targets = [
            Target::thread(4, "t4"),
            Target::thread(2, "t2"),
            Target::thread(1, "t1"),
            Target::thread(3, "t3"),
            Target::thread(1, "t5"),
        ];
        let (moves, unmoved) = move_by_name(&targets, &accounts, "Receipts");
        assert_eq!(
            moves,
            vec![
                PluginHostAction::MoveToAccountFolder {
                    account_id: 1,
                    folder_id: "receipts-1".into(),
                    folder_name: "Receipts".into(),
                    targets: vec![Target::thread(1, "t1"), Target::thread(1, "t5")],
                },
                PluginHostAction::MoveToAccountFolder {
                    account_id: 2,
                    folder_id: "receipts-2".into(),
                    folder_name: "receipts".into(),
                    targets: vec![Target::thread(2, "t2")],
                },
            ]
        );
        assert_eq!(
            unmoved,
            vec![
                (3, vec![Target::thread(3, "t3")]),
                (4, vec![Target::thread(4, "t4")]),
            ]
        );
    }
}
