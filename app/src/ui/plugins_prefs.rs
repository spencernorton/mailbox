//! Preferences → Plugins: enable/disable built-in and external plugins and
//! configure each plugin's declarative settings without writing custom UI per
//! plugin.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use mailrs_domain::translate::{fill, fill_plural, gettext};

use crate::app::App;
use mailrs_client::plugins::{
    PluginKind, PluginMeta, PluginSettingKind, PluginSettingSpec, external, packages,
};
use mailrs_client::settings::{Change, PluginConfig};

pub fn page(app: &Rc<App>, toasts: &adw::ToastOverlay) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(gettext("Plugins"))
        .name("plugins")
        .icon_name("application-x-addon-symbolic")
        .build();

    let built_in_group = adw::PreferencesGroup::builder()
        .title(gettext("Built-in Plugins"))
        .description(gettext(
            "Lightweight extensions included with Penguin Mail. Enabled plugins can add unified folders and actions across all accounts.",
        ))
        .build();
    let external_group = adw::PreferencesGroup::builder()
        .title(gettext("Installed Plugins"))
        .description(glib::markup_escape_text(&fill(
            &gettext(
                "Drop a folder containing a plugin.toml manifest into {folder}. Installed plugins stay off until you turn them on.",
            ),
            &[("folder", &external::own_folder().to_string_lossy())],
        )))
        .build();

    let header_actions = gtk::Box::builder().spacing(6).build();
    let open_btn = gtk::Button::builder()
        .label(gettext("Open Folder"))
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("Open Penguin Mail's plugins folder"))
        .build();
    super::name(&open_btn, &gettext("Open Plugins Folder"));
    open_btn.connect_clicked(open_plugins_folder);
    header_actions.append(&open_btn);

    let reload_btn = gtk::Button::builder()
        .label(gettext("Reload"))
        .valign(gtk::Align::Center)
        .tooltip_text(gettext("Scan the plugins folder for changes"))
        .build();
    super::name(&reload_btn, &gettext("Reload Plugins"));
    header_actions.append(&reload_btn);
    external_group.set_header_suffix(Some(&header_actions));

    page.add(&built_in_group);
    page.add(&external_group);

    let built_in_rows: Rc<std::cell::RefCell<Vec<gtk::Widget>>> = Default::default();
    let external_rows: Rc<std::cell::RefCell<Vec<gtk::Widget>>> = Default::default();

    let populate: Rc<dyn Fn()> = {
        let app = Rc::clone(app);
        let built_in_group = built_in_group.clone();
        let external_group = external_group.clone();
        let built_in_rows = Rc::clone(&built_in_rows);
        let external_rows = Rc::clone(&external_rows);
        Rc::new(move || {
            for widget in built_in_rows.borrow_mut().drain(..) {
                built_in_group.remove(&widget);
            }
            for widget in external_rows.borrow_mut().drain(..) {
                external_group.remove(&widget);
            }
            let settings = app.settings();
            let entries: Vec<(PluginMeta, bool, PluginConfig, Vec<PluginSettingSpec>)> = app
                .plugins_with(|registry| {
                    registry
                        .all()
                        .map(|(meta, plugin)| {
                            let enabled = registry.is_enabled(&meta.id, &settings);
                            let config = registry.config_for(&meta.id, &settings);
                            (meta.clone(), enabled, config, plugin.settings_schema())
                        })
                        .collect()
                });
            let scripts = entries
                .iter()
                .any(|(meta, ..)| matches!(meta.kind, PluginKind::External { scripts: true, .. }));
            if scripts && let Err(reason) = external::bwrap() {
                let row = adw::ActionRow::builder()
                    .title(gettext("Scripts Cannot Run"))
                    .subtitle(glib::markup_escape_text(&reason))
                    .build();
                row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
                external_group.add(&row);
                external_rows.borrow_mut().push(row.upcast());
            }
            let mut ext_count = 0usize;
            for (meta, enabled, config, schema) in entries {
                let row = plugin_row(&app, &meta, enabled, &config, &schema);
                match meta.kind {
                    PluginKind::BuiltIn => {
                        built_in_group.add(&row);
                        built_in_rows.borrow_mut().push(row.upcast());
                    }
                    PluginKind::External { .. } => {
                        ext_count += 1;
                        external_group.add(&row);
                        external_rows.borrow_mut().push(row.upcast());
                    }
                }
            }
            if ext_count == 0 {
                let empty = adw::ActionRow::builder()
                    .title(gettext("No Installed Plugins Found"))
                    .subtitle(gettext(
                        "Add a subfolder with plugin.toml, then click Reload.",
                    ))
                    .build();
                external_group.add(&empty);
                external_rows.borrow_mut().push(empty.upcast());
            }
        })
    };
    populate();

    let weak_app = Rc::downgrade(app);
    let toasts = toasts.clone();
    let repopulate = Rc::clone(&populate);
    reload_btn.connect_clicked(move |_| {
        let Some(app) = weak_app.upgrade() else {
            return;
        };
        let count = app.reload_plugins();
        repopulate();
        let message = fill_plural(
            "{count} plugin loaded",
            "{count} plugins loaded",
            count,
            &[("count", &count.to_string())],
        );
        toasts.add_toast(adw::Toast::new(&message));
    });

    page
}

fn plugin_row(
    app: &Rc<App>,
    meta: &PluginMeta,
    enabled: bool,
    config: &PluginConfig,
    schema: &[PluginSettingSpec],
) -> adw::ExpanderRow {
    let network = matches!(meta.kind, PluginKind::External { network: true, .. });
    let row = crate::ui::disclosure::row(
        adw::ExpanderRow::builder()
            .use_markup(false)
            .title(&meta.name)
            .subtitle(subtitle(meta, config))
            .enable_expansion(true)
            .expanded(false)
            .build(),
    );
    row.add_prefix(&gtk::Image::from_icon_name(&meta.icon));

    let toggle = gtk::Switch::builder()
        .active(enabled)
        .valign(gtk::Align::Center)
        .build();
    super::name(
        &toggle,
        &fill(&gettext("Enable {plugin}"), &[("plugin", &meta.name)]),
    );
    let weak = Rc::downgrade(app);
    let folder = meta.folder().map(str::to_owned);
    // Weak, as the row holds the switch and the switch this closure.
    let (plugin, shown) = (meta.clone(), row.downgrade());
    toggle.connect_active_notify(move |sw| {
        let Some(app) = weak.upgrade() else { return };
        app.change_settings(Change::PluginEnabled {
            id: plugin.id.clone(),
            enabled: sw.is_active(),
            network,
            folder: folder.clone(),
        });
        // Pressing the switch agrees to the network or turns the plugin
        // off, so the reason it was held off no longer stands.
        if let Some(row) = shown.upgrade() {
            let config = app.settings_with(|s| app.plugins_with(|r| r.config_for(&plugin.id, s)));
            row.set_subtitle(&subtitle(&plugin, &config));
        }
    });
    row.add_suffix(&toggle);

    if schema.is_empty() {
        let info = adw::ActionRow::builder()
            .title(gettext("No Additional Settings"))
            .subtitle(gettext(
                "This plugin works automatically once enabled.",
            ))
            .build();
        row.add_row(&info);
    } else {
        for spec in schema {
            row.add_row(&setting_row(app, &meta.id, meta.folder(), config, spec));
        }
    }
    if meta.kind == PluginKind::BuiltIn && meta.id == packages::ID {
        for carrier in crate::ui::packages::connect::rows(app) {
            row.add_row(&carrier);
        }
    }
    row
}

/// The row's subtitle: the description, the version, and what the plugin
/// can reach.
fn subtitle(meta: &PluginMeta, config: &PluginConfig) -> String {
    let desc = meta.description.trim().trim_end_matches('.');
    let mut parts = vec![fill(
        &gettext("Version {version}"),
        &[("version", &meta.version)],
    )];
    if !desc.is_empty() {
        parts.insert(0, desc.to_string());
    }
    if matches!(meta.kind, PluginKind::External { network: true, .. }) {
        parts.push(gettext(
            "Can reach the internet, your local network and this computer",
        ));
        // Switched on before an update asked for the network, which the
        // person has not agreed to, so the registry holds it off.
        if config.enabled == Some(true) && !config.network {
            parts.push(gettext(
                "Turned off because it now asks to reach the internet",
            ));
        }
    }
    parts.join(" · ")
}

fn setting_row(
    app: &Rc<App>,
    plugin_id: &str,
    folder: Option<&str>,
    config: &PluginConfig,
    spec: &PluginSettingSpec,
) -> gtk::Widget {
    match &spec.kind {
        PluginSettingKind::Bool { default } => {
            let active = config
                .values
                .get(&spec.key)
                .map(|v| !matches!(v.as_str(), "false" | "0" | "no"))
                .unwrap_or(*default);
            let row = adw::SwitchRow::builder()
                .use_markup(false)
                .title(&spec.label)
                .subtitle(&spec.description)
                .active(active)
                .build();
            let weak = Rc::downgrade(app);
            let pid = plugin_id.to_string();
            let folder = folder.map(str::to_owned);
            let key = spec.key.clone();
            row.connect_active_notify(move |sw| {
                if let Some(app) = weak.upgrade() {
                    app.change_settings(Change::PluginSetting {
                        id: pid.clone(),
                        key: key.clone(),
                        value: if sw.is_active() { "true" } else { "false" }.into(),
                        folder: folder.clone(),
                    });
                }
            });
            row.upcast()
        }
        PluginSettingKind::Choice { default, options } => {
            let current = config
                .values
                .get(&spec.key)
                .map(String::as_str)
                .unwrap_or(default.as_str());
            let labels: Vec<&str> = options.iter().map(|(_, label)| label.as_str()).collect();
            let selected = options
                .iter()
                .position(|(val, _)| val == current)
                .unwrap_or(0) as u32;
            let row = adw::ComboRow::builder()
                .use_markup(false)
                .title(&spec.label)
                .subtitle(&spec.description)
                .model(&gtk::StringList::new(&labels))
                .selected(selected)
                .build();
            super::combo_value::widen_value(&row);
            let weak = Rc::downgrade(app);
            let pid = plugin_id.to_string();
            let folder = folder.map(str::to_owned);
            let key = spec.key.clone();
            let values: Vec<String> = options.iter().map(|(val, _)| val.clone()).collect();
            row.connect_selected_notify(move |combo| {
                if let (Some(app), Some(val)) =
                    (weak.upgrade(), values.get(combo.selected() as usize))
                {
                    app.change_settings(Change::PluginSetting {
                        id: pid.clone(),
                        key: key.clone(),
                        value: val.clone(),
                        folder: folder.clone(),
                    });
                }
            });
            row.upcast()
        }
        PluginSettingKind::Text {
            default,
            placeholder,
        } => {
            let current = config
                .values
                .get(&spec.key)
                .map(String::as_str)
                .unwrap_or(default.as_str());
            let row = adw::EntryRow::builder()
                .use_markup(false)
                .title(&spec.label)
                .text(current)
                .show_apply_button(true)
                .build();
            let tip = [&spec.description, placeholder]
                .into_iter()
                .find(|text| !text.is_empty());
            row.set_tooltip_text(tip.map(String::as_str));
            super::describe(&row, &spec.label, &spec.description);
            let weak = Rc::downgrade(app);
            let pid = plugin_id.to_string();
            let folder = folder.map(str::to_owned);
            let key = spec.key.clone();
            row.connect_apply(move |entry| {
                if let Some(app) = weak.upgrade() {
                    app.change_settings(Change::PluginSetting {
                        id: pid.clone(),
                        key: key.clone(),
                        value: entry.text().trim().to_string(),
                        folder: folder.clone(),
                    });
                }
            });
            row.upcast()
        }
    }
}

fn open_plugins_folder(button: &gtk::Button) {
    let dir = external::own_folder();
    if let Err(err) = std::fs::create_dir_all(&dir) {
        tracing::warn!(folder = %dir.display(), error = %err, "could not create plugins folder");
        return;
    }
    let window = button.root().and_downcast::<gtk::Window>();
    gtk::FileLauncher::new(Some(&gio::File::for_path(&dir))).launch(
        window.as_ref(),
        gio::Cancellable::NONE,
        |_| {},
    );
}

/// In a demo app, pressing the switch of a plugin held off for asking for
/// the network saves the person's agreement and takes that reason off its
/// row. The plugin is not installed, so its row reads as one with nothing
/// saved; what the switch saved is read from the settings.
#[cfg(test)]
pub(crate) fn check_switch_clears_the_reason(app: &Rc<App>) {
    let meta = PluginMeta {
        id: "paperless".into(),
        name: "Paperless".into(),
        description: String::new(),
        version: "1.0.0".into(),
        icon: "document-save-symbolic".into(),
        kind: PluginKind::External {
            dir: "/plugins/paperless".into(),
            folder: "paperless".into(),
            network: true,
            scripts: true,
        },
        default_enabled: false,
    };
    let held = PluginConfig {
        enabled: Some(true),
        ..Default::default()
    };
    let row = plugin_row(app, &meta, false, &held, &[]);
    let why = gettext("Turned off because it now asks to reach the internet");
    assert!(row.subtitle().contains(why.as_str()), "{}", row.subtitle());
    let toggle = crate::ui::preferences::dialog::descendants(row.upcast_ref())
        .into_iter()
        .find_map(|widget| widget.downcast::<gtk::Switch>().ok())
        .expect("the row has its switch");
    toggle.set_active(true);
    let saved = app.settings_with(|s| s.plugins.get("paperless").cloned());
    let saved = saved.expect("the switch saves the plugin's config");
    assert_eq!(
        (saved.enabled, saved.network, saved.folder.as_deref()),
        (Some(true), true, Some("paperless")),
        "the switch saves the agreement to the network, for the plugin's folder"
    );
    assert!(
        !row.subtitle().contains(why.as_str()),
        "the switch takes the reason off the row: {}",
        row.subtitle()
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::subtitle;
    use mailrs_client::plugins::{PluginKind, PluginMeta};
    use mailrs_client::settings::PluginConfig;

    /// A plugin that was on, then updated to ask for the internet, is off
    /// until the person agrees; its row says why.
    #[test]
    fn a_plugin_turned_off_for_asking_for_the_network_says_why() {
        let meta = |network| PluginMeta {
            id: "paperless".into(),
            name: "Paperless".into(),
            description: "Send receipts to Paperless.".into(),
            version: "1.0.0".into(),
            icon: "document-save-symbolic".into(),
            kind: PluginKind::External {
                dir: PathBuf::from("/plugins/paperless"),
                folder: "paperless".into(),
                network,
                scripts: true,
            },
            default_enabled: false,
        };
        let config = |enabled, network| PluginConfig {
            enabled,
            network,
            ..Default::default()
        };
        let why = "Turned off because it now asks to reach the internet";
        assert_eq!(
            subtitle(&meta(true), &config(Some(true), false)),
            format!(
                "Send receipts to Paperless · Version 1.0.0 · \
                 Can reach the internet, your local network and this computer · {why}"
            )
        );
        for (network, enabled, agreed) in [
            (true, Some(true), true),
            (true, Some(false), false),
            (true, None, false),
            (false, Some(true), false),
        ] {
            assert!(
                !subtitle(&meta(network), &config(enabled, agreed)).contains(why),
                "{network} {enabled:?} {agreed}"
            );
        }
    }
}
