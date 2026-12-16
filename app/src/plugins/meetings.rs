//! Built-in Meeting Links plugin: offers the person's own meeting room,
//! such as a Zoom personal room, in the event editor's Meeting row, named
//! after its service as a personal link.

use mailrs_domain::translate::{fill, gettext};

use super::{
    MeetingLink, Plugin, PluginKind, PluginMeetingProvider, PluginMeta, PluginSettingKind,
    PluginSettingSpec,
};
use crate::settings::PluginConfig;

pub const ID: &str = "meetings";
pub const SETTING_PERSONAL_LINK: &str = "personal_link";

pub struct MeetingLinksPlugin;

impl Plugin for MeetingLinksPlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID.into(),
            name: gettext("Meeting Links"),
            description: gettext(
                "Offers your personal meeting link, such as a Zoom personal room, when you add a meeting to an event.",
            ),
            version: "1.0.0".into(),
            icon: "camera-video-symbolic".into(),
            kind: PluginKind::BuiltIn,
            default_enabled: true,
        }
    }

    fn settings_schema(&self) -> Vec<PluginSettingSpec> {
        vec![PluginSettingSpec {
            key: SETTING_PERSONAL_LINK.into(),
            label: gettext("Personal Meeting Link"),
            description: String::new(),
            kind: PluginSettingKind::Text {
                default: String::new(),
                placeholder: "https://zoom.us/j/1234567890".into(),
            },
        }]
    }

    fn meeting_providers(&self, config: &PluginConfig) -> Vec<PluginMeetingProvider> {
        // shortcut: an invalid link is silently not offered, since Preferences shows no error for a text setting; validate there when that page grows one.
        let Some(link) = config
            .values
            .get(SETTING_PERSONAL_LINK)
            .and_then(|value| crate::meeting::checked(value))
        else {
            return Vec::new();
        };
        vec![PluginMeetingProvider {
            plugin_id: ID.into(),
            id: "personal".into(),
            // Named apart from the account's own call on the same service,
            // which makes a new meeting instead of using this one.
            name: crate::meeting::service_of(&link).map_or_else(
                || gettext("Meeting Link"),
                |service| {
                    fill(
                        &gettext("{service} (personal link)"),
                        &[("service", service)],
                    )
                },
            ),
            link: MeetingLink::Fixed(link),
        }]
    }
}
