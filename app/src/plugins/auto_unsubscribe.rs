//! Built-in Auto-Unsubscribe plugin: exposes a single, non-account-specific
//! **Auto-Unsubscribe** folder in the main sidebar that accepts drag-and-drop
//! (and context-menu actions) of any email from any account.
//!
//! Three clean operating modes:
//! - `auto` (default): if the dropped message's account has a server folder
//!   matching `server_folder` (default `Unsubscribe Queue`), move the message
//!   into that account's server folder so existing server-side unsubscribe
//!   automation runs normally across devices. For accounts without that folder
//!   (e.g. secondary/shared mailboxes, Gmail, IMAP, JMAP, POP3), run Mailbox's
//!   built-in cross-account auto-unsubscribe ladder immediately.
//! - `local`: always run Mailbox's built-in auto-unsubscribe ladder locally
//!   for every account.
//! - `server_folder`: always route to each account's matching server folder.

use mailrs_domain::translate::gettext;
use mailrs_sync::PluginMailbox;

use super::{
    LocalAfterAction, Plugin, PluginActionContribution, PluginDropInput, PluginFolderContribution,
    PluginHostAction, PluginKind, PluginMeta, PluginSettingKind, PluginSettingSpec, missing_folder,
    move_by_name,
};
use crate::settings::PluginConfig;

pub const ID: &str = "auto-unsubscribe";
pub const FOLDER_ID: &str = "queue";
pub const ACTION_ENQUEUE: &str = "enqueue";
pub const ICON: &str = "action-unavailable-symbolic";

pub const SETTING_MODE: &str = "mode";
pub const SETTING_SERVER_FOLDER: &str = "server_folder";
pub const SETTING_AFTER_LOCAL: &str = "after_local";
pub const SETTING_HIDE_ACCOUNT_FOLDERS: &str = "hide_account_folders";

pub const MODE_AUTO: &str = "auto";
pub const MODE_LOCAL: &str = "local";
pub const MODE_SERVER_FOLDER: &str = "server_folder";
pub const DEFAULT_SERVER_FOLDER: &str = "Unsubscribe Queue";

pub struct AutoUnsubscribePlugin;

impl AutoUnsubscribePlugin {
    fn mode(config: &PluginConfig) -> &str {
        config
            .values
            .get(SETTING_MODE)
            .map(String::as_str)
            .filter(|v| matches!(*v, MODE_AUTO | MODE_LOCAL | MODE_SERVER_FOLDER))
            .unwrap_or(MODE_AUTO)
    }

    fn server_folder(config: &PluginConfig) -> String {
        config
            .values
            .get(SETTING_SERVER_FOLDER)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_SERVER_FOLDER.to_string())
    }

    fn after_local(config: &PluginConfig) -> LocalAfterAction {
        config
            .values
            .get(SETTING_AFTER_LOCAL)
            .map(|s| LocalAfterAction::parse(s))
            .unwrap_or(LocalAfterAction::Archive)
    }

    fn hide_account_folders(config: &PluginConfig) -> bool {
        config
            .values
            .get(SETTING_HIDE_ACCOUNT_FOLDERS)
            .map(|s| !matches!(s.as_str(), "false" | "0" | "no"))
            .unwrap_or(true)
    }

    fn route_targets(&self, input: &PluginDropInput) -> Vec<PluginHostAction> {
        let after = Self::after_local(&input.config);
        let mode = Self::mode(&input.config);
        if mode == MODE_LOCAL {
            return vec![PluginHostAction::RunLocalUnsubscribe {
                targets: input.targets.clone(),
                after,
            }];
        }
        let server_folder = Self::server_folder(&input.config);
        let (mut actions, unmoved) = move_by_name(&input.targets, &input.accounts, &server_folder);
        if mode == MODE_SERVER_FOLDER {
            // An account missing from `accounts` signed out after the drop,
            // and its mail went with it.
            actions.extend(unmoved.iter().filter_map(|(account_id, _)| {
                let (account, _) = input.accounts.iter().find(|(a, _)| a.id == *account_id)?;
                Some(missing_folder(account, &server_folder))
            }));
        } else if !unmoved.is_empty() {
            // MODE_AUTO: accounts with the server queue folder keep their
            // server-side bots in sync; the rest unsubscribe here instead.
            actions.push(PluginHostAction::RunLocalUnsubscribe {
                targets: unmoved
                    .into_iter()
                    .flat_map(|(_, targets)| targets)
                    .collect(),
                after,
            });
        }
        actions
    }
}

impl Plugin for AutoUnsubscribePlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID.into(),
            name: gettext("Auto-Unsubscribe"),
            description: gettext(
                "Adds a single cross-account Auto-Unsubscribe folder to the main view; drop any email from any account into it to unsubscribe automatically.",
            ),
            version: "1.0.0".into(),
            icon: ICON.into(),
            kind: PluginKind::BuiltIn,
            default_enabled: true,
        }
    }

    fn settings_schema(&self) -> Vec<PluginSettingSpec> {
        vec![
            PluginSettingSpec {
                key: SETTING_MODE.into(),
                label: gettext("Processing Mode"),
                description: gettext(
                    "Choose whether dropped messages route to each account's server queue folder or unsubscribe directly in Penguin Mail.",
                ),
                kind: PluginSettingKind::Choice {
                    default: MODE_AUTO.into(),
                    options: vec![
                        (
                            MODE_AUTO.into(),
                            gettext("Automatic"),
                        ),
                        (
                            MODE_LOCAL.into(),
                            gettext("Built-in immediate"),
                        ),
                        (
                            MODE_SERVER_FOLDER.into(),
                            gettext("Server folder only"),
                        ),
                    ],
                },
            },
            PluginSettingSpec {
                key: SETTING_SERVER_FOLDER.into(),
                label: gettext("Server Queue Folder"),
                description: gettext(
                    "Per-account folder name unified into Auto-Unsubscribe when using Automatic or Server folder mode.",
                ),
                kind: PluginSettingKind::Text {
                    default: DEFAULT_SERVER_FOLDER.into(),
                    placeholder: DEFAULT_SERVER_FOLDER.into(),
                },
            },
            PluginSettingSpec {
                key: SETTING_AFTER_LOCAL.into(),
                label: gettext("After Built-in Unsubscribe"),
                description: gettext(
                    "What to do with a message once Penguin Mail unsubscribes from its sender locally.",
                ),
                kind: PluginSettingKind::Choice {
                    default: "archive".into(),
                    options: vec![
                        ("archive".into(), gettext("Archive")),
                        ("trash".into(), gettext("Move to Trash")),
                        ("keep".into(), gettext("Keep in place")),
                    ],
                },
            },
            PluginSettingSpec {
                key: SETTING_HIDE_ACCOUNT_FOLDERS.into(),
                label: gettext("Hide Per-Account Queue Folders"),
                description: gettext(
                    "Collapse duplicate per-account Unsubscribe Queue folders under each account while Auto-Unsubscribe is active.",
                ),
                kind: PluginSettingKind::Bool { default: true },
            },
        ]
    }

    fn folders(&self, config: &PluginConfig) -> Vec<PluginFolderContribution> {
        let mode = Self::mode(config);
        let linked_folder = (mode != MODE_LOCAL).then(|| Self::server_folder(config));
        let hide_linked = linked_folder.is_some() && Self::hide_account_folders(config);
        vec![PluginFolderContribution {
            mailbox: PluginMailbox {
                plugin_id: ID.into(),
                folder_id: FOLDER_ID.into(),
                name: gettext("Auto-Unsubscribe"),
                icon: ICON.into(),
                linked_folder,
                empty_title: gettext("Auto-Unsubscribe Is Empty"),
                empty_description: gettext(
                    "Drop any email from any account here to unsubscribe automatically.",
                ),
                accepts_drop: true,
            },
            hide_linked_account_folders: hide_linked,
        }]
    }

    fn actions(&self, _config: &PluginConfig) -> Vec<PluginActionContribution> {
        vec![PluginActionContribution {
            plugin_id: ID.into(),
            action_id: ACTION_ENQUEUE.into(),
            label: gettext("Send to Auto-Unsubscribe"),
            icon: ICON.into(),
        }]
    }

    fn on_drop(&self, input: &PluginDropInput) -> Vec<PluginHostAction> {
        if input.folder_id != FOLDER_ID {
            return Vec::new();
        }
        self.route_targets(input)
    }

    fn on_action(&self, action_id: &str, input: &PluginDropInput) -> Vec<PluginHostAction> {
        if action_id != ACTION_ENQUEUE {
            return Vec::new();
        }
        self.route_targets(input)
    }
}

#[cfg(test)]
mod tests {
    use mailrs_domain::{Account, AccountId, AccountState, Label, LabelKind, Provider, Target};

    use super::*;

    fn account(id: AccountId, email: &str) -> Account {
        Account {
            id,
            email: email.into(),
            state: AccountState::Ok,
            provider: Provider::Microsoft,
            provider_name: Some("Microsoft 365".into()),
        }
    }

    fn folder(account_id: AccountId, id: &str, name: &str) -> Label {
        Label {
            account_id,
            id: id.into(),
            name: name.into(),
            kind: LabelKind::User,
            role: None,
            color: None,
        }
    }

    #[test]
    fn auto_mode_routes_mixed_multi_account_drop_cleanly() {
        let plugin = AutoUnsubscribePlugin;
        let accounts = vec![
            (
                account(1, "you@example.com"),
                vec![folder(1, "uq-spencer", "Unsubscribe Queue")],
            ),
            (
                account(2, "accounts@example.org"),
                vec![folder(2, "uq-accounts", "unsubscribe queue")],
            ),
            (account(3, "dump@example.net"), vec![]),
        ];
        let input = PluginDropInput {
            folder_id: FOLDER_ID.into(),
            targets: vec![
                Target::thread(1, "t1"),
                Target::thread(2, "t2"),
                Target::thread(3, "t3"),
            ],
            accounts,
            config: PluginConfig::default(),
        };
        let plan = plugin.on_drop(&input);
        assert_eq!(plan.len(), 3);
        assert_eq!(
            plan[0],
            PluginHostAction::MoveToAccountFolder {
                account_id: 1,
                folder_id: "uq-spencer".into(),
                folder_name: "Unsubscribe Queue".into(),
                targets: vec![Target::thread(1, "t1")],
            }
        );
        assert_eq!(
            plan[1],
            PluginHostAction::MoveToAccountFolder {
                account_id: 2,
                folder_id: "uq-accounts".into(),
                folder_name: "unsubscribe queue".into(),
                targets: vec![Target::thread(2, "t2")],
            }
        );
        assert_eq!(
            plan[2],
            PluginHostAction::RunLocalUnsubscribe {
                targets: vec![Target::thread(3, "t3")],
                after: LocalAfterAction::Archive,
            }
        );
    }

    #[test]
    fn local_mode_unsubscribes_all_accounts_locally_and_unlinks_server_folders() {
        let plugin = AutoUnsubscribePlugin;
        let mut config = PluginConfig::default();
        config.values.insert(SETTING_MODE.into(), MODE_LOCAL.into());
        config.values.insert(SETTING_AFTER_LOCAL.into(), "trash".into());
        let folders = plugin.folders(&config);
        assert_eq!(folders[0].mailbox.linked_folder, None);
        assert!(!folders[0].hide_linked_account_folders);

        let input = PluginDropInput {
            folder_id: FOLDER_ID.into(),
            targets: vec![Target::thread(1, "t1")],
            accounts: vec![(
                account(1, "you@example.com"),
                vec![folder(1, "uq-spencer", "Unsubscribe Queue")],
            )],
            config,
        };
        assert_eq!(
            plugin.on_drop(&input),
            vec![PluginHostAction::RunLocalUnsubscribe {
                targets: vec![Target::thread(1, "t1")],
                after: LocalAfterAction::Trash,
            }]
        );
    }

    #[test]
    fn server_folder_mode_warns_when_account_lacks_folder() {
        let plugin = AutoUnsubscribePlugin;
        let mut config = PluginConfig::default();
        config
            .values
            .insert(SETTING_MODE.into(), MODE_SERVER_FOLDER.into());
        let input = PluginDropInput {
            folder_id: FOLDER_ID.into(),
            targets: vec![Target::thread(3, "t3")],
            accounts: vec![(account(3, "dump@example.net"), vec![])],
            config,
        };
        let plan = plugin.on_drop(&input);
        assert!(matches!(&plan[0], PluginHostAction::Toast(msg) if msg.contains("dump@example.net")));
    }
}
