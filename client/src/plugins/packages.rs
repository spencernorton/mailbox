//! Built-in Packages plugin: a page of the parcels the mail tells of, and a
//! notification when one has come. The mail sync does the reading
//! ([`mailrs_sync::set_tracking`]) and [`crate::parcels`] holds the words;
//! this says that it is there and what the person can choose.

use mailrs_domain::translate::gettext;
use mailrs_sync::PluginMailbox;

use super::{
    Plugin, PluginFolderContribution, PluginKind, PluginMeta, PluginSettingKind, PluginSettingSpec,
};
use crate::parcels::news::Wish;
use crate::settings::PluginConfig;

pub const ID: &str = mailrs_store::parcels::PLUGIN;
pub const PAGE_ID: &str = "page";
pub const ICON: &str = "penguin-mail-parcel-symbolic";

pub const SETTING_NOTIFY: &str = "notify";
const NOTIFY_DELIVERED: &str = "delivered";
const NOTIFY_OUT_TOO: &str = "out-for-delivery";
const NOTIFY_NEVER: &str = "never";
pub const SETTING_LOOK_UP: &str = "look-up";

pub struct PackagesPlugin;

impl PackagesPlugin {
    /// Which parcels the person wants to hear of.
    pub fn wish(config: &PluginConfig) -> Wish {
        match config.values.get(SETTING_NOTIFY).map(String::as_str) {
            Some(NOTIFY_OUT_TOO) => Wish::OutToo,
            Some(NOTIFY_NEVER) => Wish::Never,
            _ => Wish::Delivered,
        }
    }

    /// Whether a shop's link may be opened for the number its mail left
    /// out. Off until the person asks for it, as remote images are: it
    /// tells the shop that somebody read the mail.
    pub fn looks_up(config: &PluginConfig) -> bool {
        config
            .values
            .get(SETTING_LOOK_UP)
            .is_some_and(|on| on == "true")
    }
}

impl Plugin for PackagesPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID.into(),
            name: gettext("Packages"),
            description: gettext(
                "Finds tracking numbers in your mail, follows each package and tells you when it is delivered. The mail is read on this computer, and no carrier is asked.",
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
                key: SETTING_NOTIFY.into(),
                label: gettext("Notify Me"),
                description: gettext(
                    "Also from an inbox whose notifications are off. Click a notification to see the package.",
                ),
                kind: PluginSettingKind::Choice {
                    default: NOTIFY_DELIVERED.into(),
                    options: vec![
                        (NOTIFY_DELIVERED.into(), gettext("When delivered")),
                        (
                            NOTIFY_OUT_TOO.into(),
                            gettext("When out for delivery and delivered"),
                        ),
                        (NOTIFY_NEVER.into(), gettext("Never")),
                    ],
                },
            },
            PluginSettingSpec {
                key: SETTING_LOOK_UP.into(),
                label: gettext("Look Up Missing Tracking Numbers"),
                description: gettext(
                    "A package without a number is not listed. If its mail has a tracking link, open the link in the background to find the number. The shop can see that it was opened.",
                ),
                kind: PluginSettingKind::Bool { default: false },
            },
        ]
    }

    fn folders(&self, _config: &PluginConfig) -> Vec<PluginFolderContribution> {
        vec![PluginFolderContribution {
            mailbox: PluginMailbox {
                plugin_id: ID.into(),
                folder_id: PAGE_ID.into(),
                name: gettext("Packages"),
                icon: ICON.into(),
                linked_folder: None,
                empty_title: gettext("No Packages"),
                empty_description: String::new(),
                accepts_drop: false,
                page: true,
            },
            hide_linked_account_folders: false,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_person_hears_of_deliveries_alone() {
        let mut config = PluginConfig::default();
        assert_eq!(PackagesPlugin::wish(&config), Wish::Delivered);
        let PluginSettingKind::Choice { default, options } =
            &PackagesPlugin.settings_schema()[0].kind
        else {
            panic!("a choice");
        };
        assert_eq!(default, NOTIFY_DELIVERED);
        // Every choice Preferences offers is one the plugin knows.
        let wishes: Vec<Wish> = options
            .iter()
            .map(|(value, _)| {
                config.values.insert(SETTING_NOTIFY.into(), value.clone());
                PackagesPlugin::wish(&config)
            })
            .collect();
        assert_eq!(wishes, [Wish::Delivered, Wish::OutToo, Wish::Never]);
    }

    #[test]
    fn no_link_is_opened_before_the_person_asks_for_it() {
        let mut config = PluginConfig::default();
        assert!(!PackagesPlugin::looks_up(&config));
        assert_eq!(
            PackagesPlugin.settings_schema()[1].kind,
            PluginSettingKind::Bool { default: false }
        );
        for (saved, expected) in [("true", true), ("false", false)] {
            config.values.insert(SETTING_LOOK_UP.into(), saved.into());
            assert_eq!(PackagesPlugin::looks_up(&config), expected);
        }
    }
}
