//! External declarative & script plugin loader.
//!
//! Users and estate operators can drop lightweight plugins into
//! `~/.config/penguin-mail/plugins/<slug>/plugin.toml` without recompiling
//! Mailbox. External plugins start disabled by default until explicitly enabled
//! in Preferences → Plugins. Their scripts run in the skills sandbox: the
//! plugin folder read-only at `/skill`, a fresh `/work` as the home folder,
//! a cleared environment, and no network unless the manifest sets
//! `network = true`.
//!
//! Example `plugin.toml`:
//! ```toml
//! id = "paperless-receipts"
//! name = "Paperless Receipts"
//! description = "Send receipts to Paperless-ngx"
//! version = "1.0.0"
//! icon = "document-save-symbolic"
//! network = true
//!
//! [[folders]]
//! id = "inbox"
//! name = "Paperless Queue"
//! icon = "document-save-symbolic"
//! accepts_drop = true
//! linked_account_folder = ""
//! on_drop_command = "handle_drop.py"
//!
//! [[meeting_providers]]
//! id = "new-room"
//! name = "New Jitsi Room"
//! create_command = "make_meeting.py"
//! ```

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{AccountId, Target};
use mailrs_sync::PluginMailbox;
use serde::{Deserialize, Serialize};

use super::{
    ExternalCommand, MeetingLink, Plugin, PluginActionContribution, PluginDropInput,
    PluginFolderContribution, PluginHostAction, PluginKind, PluginMeetingProvider, PluginMeta,
    PluginSettingKind, PluginSettingSpec, move_by_name,
};
use crate::assistant::sources::skills::sandbox::{self, Jail};
use crate::assistant::sources::skills::shell::{Scratch, scratch_root};
use crate::settings::PluginConfig;

/// Maximum manifest size read from disk.
const MANIFEST_CAP: usize = 64 * 1024;
/// How long one script may run and how much it may print, standard output
/// and standard error together.
const LIMITS: sandbox::Limits = sandbox::Limits {
    time: Duration::from_secs(30),
    output: 256 * 1024,
};

/// Default user directory holding external plugins.
pub fn own_folder() -> PathBuf {
    crate::folders::config()
        .join("penguin-mail")
        .join("plugins")
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    /// Lets the plugin's scripts reach the internet.
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub folders: Vec<FolderManifest>,
    #[serde(default)]
    pub actions: Vec<ActionManifest>,
    #[serde(default)]
    pub settings: Vec<SettingManifest>,
    #[serde(default)]
    pub meeting_providers: Vec<MeetingProviderManifest>,
}

/// A video call the event editor's Meeting row offers, whose script makes
/// the link when the person picks it.
#[derive(Debug, Clone, Deserialize)]
pub struct MeetingProviderManifest {
    pub id: String,
    pub name: String,
    pub create_command: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FolderManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_folder_icon")]
    pub icon: String,
    #[serde(default = "default_true")]
    pub accepts_drop: bool,
    #[serde(default)]
    pub linked_account_folder: Option<String>,
    #[serde(default)]
    pub hide_linked_account_folders: bool,
    #[serde(default)]
    pub empty_title: Option<String>,
    #[serde(default)]
    pub empty_description: Option<String>,
    #[serde(default)]
    pub on_drop_command: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ActionManifest {
    pub id: String,
    pub label: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    #[serde(default)]
    pub command: Option<String>,
    /// Optional target folder id to route into if no separate command is set.
    #[serde(default)]
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SettingManifest {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_text_kind")]
    pub kind: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default)]
    pub options: Vec<(String, String)>,
}

fn default_version() -> String {
    "0.1.0".into()
}
fn default_icon() -> String {
    "application-x-addon-symbolic".into()
}
fn default_folder_icon() -> String {
    "folder-symbolic".into()
}
fn default_true() -> bool {
    true
}
fn default_text_kind() -> String {
    "text".into()
}

/// Sanitized JSON payload sent on stdin to an external plugin command.
#[derive(Debug, Clone, Serialize)]
pub struct CommandPayload {
    /// `"drop"`, `"action"` or `"meeting"`.
    pub event: String,
    pub plugin_id: String,
    /// The meeting provider's id for a meeting.
    pub folder_id: String,
    pub action_id: Option<String>,
    pub settings: BTreeMap<String, String>,
    pub messages: Vec<PayloadMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meeting: Option<MeetingPayload>,
}

/// The event a meeting command makes a link for, as the editor holds it.
#[derive(Debug, Clone, Serialize)]
pub struct MeetingPayload {
    pub title: String,
    /// Unix epoch milliseconds.
    pub start: i64,
    pub end: i64,
    pub zone: String,
    pub all_day: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PayloadMessage {
    pub account_id: AccountId,
    pub account_email: String,
    pub thread_id: String,
    pub message_id: Option<String>,
    pub subject: String,
    pub from: String,
    pub snippet: String,
    pub date: i64,
}

/// The JSON answer an external plugin script prints.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommandResponse {
    pub toast: Option<String>,
    /// Optional post-action triage: `"archive"`, `"trash"`, or `"none"`.
    pub triage: Option<String>,
    /// Optional per-account server folder name to move the messages into.
    pub move_to_folder: Option<String>,
    /// Optional item status stored in `plugin_items` (`"queued"`, `"done"`, `"failed"`, etc.).
    pub status: Option<String>,
    pub summary: Option<String>,
    pub detail_url: Option<String>,
    /// A meeting command's call link.
    pub url: Option<String>,
}

/// An external plugin backed by a `plugin.toml` directory on disk.
#[derive(Debug, Clone)]
pub struct ExternalPlugin {
    dir: PathBuf,
    /// The folder entry's own name in the plugins folder.
    folder: String,
    manifest: Manifest,
}

/// Discovers valid external plugins inside `root`, sorted stably by name/id.
/// Linked folders and manifests are followed, as Nix and GNU Stow install
/// them; scripts stay inside their plugin's folder through [`resolve_script`].
pub fn discover(root: &Path) -> Vec<ExternalPlugin> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let home = crate::folders::home();
    let home = home.canonicalize().unwrap_or(home);
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("plugin.toml");
        if !manifest_path.is_file() {
            continue;
        }
        match load_one(&path, &manifest_path, &home) {
            Ok(plugin) => found.push(plugin),
            Err(reason) => {
                tracing::warn!(folder = %path.display(), %reason, "skipping external plugin");
            }
        }
    }
    found.sort_by(|a, b| {
        a.manifest
            .name
            .cmp(&b.manifest.name)
            .then_with(|| a.manifest.id.cmp(&b.manifest.id))
    });
    found
}

fn load_one(dir: &Path, manifest_path: &Path, home: &Path) -> Result<ExternalPlugin, String> {
    let canonical = dir.canonicalize().map_err(|e| e.to_string())?;
    // The folder becomes the sandbox's `/skill`, which must never show the
    // home folder.
    if home.starts_with(&canonical) {
        return Err("the plugin folder holds the home folder".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(manifest_path)
        .and_then(|file| file.take(MANIFEST_CAP as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > MANIFEST_CAP {
        return Err("plugin.toml exceeds 64 KiB limit".into());
    }
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| e.to_string())?;
    if !valid_slug(&manifest.id) {
        return Err("invalid plugin id (use lowercase ASCII letters, digits, '-' or '_')".into());
    }
    if manifest.name.trim().is_empty() {
        return Err("plugin name must not be empty".into());
    }
    for folder in &manifest.folders {
        if !valid_slug(&folder.id) || folder.name.trim().is_empty() {
            return Err(format!("invalid folder declaration '{}'", folder.id));
        }
        if let Some(cmd) = &folder.on_drop_command {
            resolve_script(&canonical, cmd)?;
        }
    }
    for action in &manifest.actions {
        if !valid_slug(&action.id) || action.label.trim().is_empty() {
            return Err(format!("invalid action declaration '{}'", action.id));
        }
        if let Some(cmd) = &action.command {
            resolve_script(&canonical, cmd)?;
        }
    }
    for setting in &manifest.settings {
        check_setting(setting)?;
    }
    let mut provider_ids = std::collections::HashSet::new();
    for provider in &manifest.meeting_providers {
        if !valid_slug(&provider.id)
            || provider.name.trim().is_empty()
            || !provider_ids.insert(provider.id.as_str())
        {
            return Err(format!(
                "invalid meeting provider declaration '{}'",
                provider.id
            ));
        }
        resolve_script(&canonical, &provider.create_command)?;
    }
    Ok(ExternalPlugin {
        dir: canonical,
        // The entry's name as `discover` read it, not the link's target.
        // One that is not UTF-8 keeps every byte, after a '/' no entry
        // name holds, so two such names never read as the same folder.
        folder: dir.file_name().map_or_else(String::new, |name| {
            name.to_str().map_or_else(
                || format!("/{}", name.as_encoded_bytes().escape_ascii()),
                str::to_owned,
            )
        }),
        manifest,
    })
}

/// Refuses a setting Preferences could not show as written.
fn check_setting(setting: &SettingManifest) -> Result<(), String> {
    let key = &setting.key;
    let offered = |value: &str| setting.options.iter().any(|(option, _)| option == value);
    match setting.kind.as_str() {
        "text" | "bool" => Ok(()),
        "choice" if setting.options.is_empty() => {
            Err(format!("choice setting '{key}' has no options"))
        }
        "choice" if !setting.default.is_empty() && !offered(&setting.default) => Err(format!(
            "setting '{key}' defaults to a value it does not offer"
        )),
        "choice" => Ok(()),
        kind => Err(format!("setting '{key}' has unknown kind '{kind}'")),
    }
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Resolves `rel` strictly inside `plugin_dir`, rejecting absolute paths,
/// parent traversal (`..`), and symlinks escaping `plugin_dir`.
pub fn resolve_script(plugin_dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err("command path is empty".into());
    }
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "command path '{trimmed}' must be relative inside plugin dir"
        ));
    }
    let joined = plugin_dir.join(rel_path);
    let canonical = joined
        .canonicalize()
        .map_err(|e| format!("command '{trimmed}' not found: {e}"))?;
    if !canonical.starts_with(plugin_dir) {
        return Err(format!("command '{trimmed}' escapes plugin directory"));
    }
    if !canonical.is_file() {
        return Err(format!("command '{trimmed}' is not a regular file"));
    }
    Ok(canonical)
}

/// Bubblewrap, or why plugin scripts cannot run here: Flatpak and Snap put
/// the app in a sandbox bubblewrap cannot start inside, and macOS or a
/// system without a working bubblewrap has none to start.
pub fn bwrap() -> Result<PathBuf, String> {
    crate::packaging::BUILT_FOR
        .runs_skills()
        .then(sandbox::check)
        .and_then(Result::ok)
        .ok_or_else(|| {
            gettext("Plugin scripts need bubblewrap, which is missing or cannot start here.")
        })
}

/// Runs an external plugin script in the sandbox with the payload as JSON on
/// stdin, and reads its JSON answer.
pub async fn run_command(
    plugin_dir: &Path,
    command: &str,
    network: bool,
    payload: &CommandPayload,
) -> Result<CommandResponse, String> {
    let bwrap = bwrap()?;
    let script = resolve_script(plugin_dir, command)?;
    let relative = script.strip_prefix(plugin_dir).map_err(|e| e.to_string())?;
    let line = format!(
        "cd \"$SKILL\" && exec ./'{}'",
        relative.to_string_lossy().replace('\'', r"'\''")
    );
    let input = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    // Dropped after the run, which removes the folder.
    let scratch = Scratch::new(scratch_root());
    let work = scratch.get().map_err(|e| e.to_string())?;
    let jail = Jail {
        program: &bwrap,
        skill: plugin_dir,
        work: &work,
        network,
    };
    let run = sandbox::run(&jail, &line, Some(&input), LIMITS)
        .await
        .map_err(|e| e.to_string())?;
    answer(&run, LIMITS)
}

/// What one run says: the script's answer, or the reason it gave none.
fn answer(run: &sandbox::Run, limits: sandbox::Limits) -> Result<CommandResponse, String> {
    if run.timed_out {
        return Err(fill(
            &gettext("The plugin ran past {seconds} seconds and was stopped"),
            &[("seconds", &limits.time.as_secs().to_string())],
        ));
    }
    if run.truncated {
        return Err(gettext("The plugin's answer was too long"));
    }
    if run.exit_code != Some(0) {
        let last = run
            .output
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty());
        return Err(match last {
            Some(line) => line.to_string(),
            None => fill(
                &gettext("The plugin stopped with exit status {code}"),
                &[(
                    "code",
                    &run.exit_code
                        .map_or_else(|| "?".into(), |code| code.to_string()),
                )],
            ),
        });
    }
    parse_response(&run.output)
}

/// The answer in a script's output: the whole output when it is one JSON
/// object, else the last line that is one. Standard error shares the pipe,
/// so logging around the answer, or in place of it, is no failure.
fn parse_response(output: &str) -> Result<CommandResponse, String> {
    let object = |text: &str| {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .filter(serde_json::Value::is_object)
    };
    let Some(found) = object(output).or_else(|| output.lines().rev().find_map(object)) else {
        return Ok(CommandResponse::default());
    };
    let mut response: CommandResponse = serde_json::from_value(found)
        .map_err(|_| gettext("The plugin's answer is not valid JSON"))?;
    // The link opens outside the sandbox, so a script may only point at a
    // web page, never a file or another program's URL scheme.
    response.detail_url = response.detail_url.filter(|url| web_link(url));
    Ok(response)
}

fn web_link(url: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    })
}

impl Plugin for ExternalPlugin {
    fn meta(&self) -> PluginMeta {
        let has_cmd = self
            .manifest
            .folders
            .iter()
            .any(|f| f.on_drop_command.is_some())
            || self.manifest.actions.iter().any(|a| a.command.is_some())
            || !self.manifest.meeting_providers.is_empty();
        PluginMeta {
            id: self.manifest.id.clone(),
            name: self.manifest.name.clone(),
            description: self.manifest.description.clone(),
            version: self.manifest.version.clone(),
            icon: self.manifest.icon.clone(),
            kind: PluginKind::External {
                dir: self.dir.clone(),
                folder: self.folder.clone(),
                network: self.manifest.network,
                scripts: has_cmd,
            },
            // External plugins always start disabled until explicitly enabled.
            default_enabled: false,
        }
    }

    fn settings_schema(&self) -> Vec<PluginSettingSpec> {
        self.manifest
            .settings
            .iter()
            .map(|s| {
                let kind = match s.kind.as_str() {
                    "bool" => PluginSettingKind::Bool {
                        default: matches!(s.default.as_str(), "true" | "1" | "yes"),
                    },
                    "choice" => PluginSettingKind::Choice {
                        default: s.default.clone(),
                        options: s.options.clone(),
                    },
                    _ => PluginSettingKind::Text {
                        default: s.default.clone(),
                        placeholder: s.placeholder.clone(),
                    },
                };
                PluginSettingSpec {
                    key: s.key.clone(),
                    label: s.label.clone(),
                    description: s.description.clone(),
                    kind,
                }
            })
            .collect()
    }

    fn folders(&self, _config: &PluginConfig) -> Vec<PluginFolderContribution> {
        self.manifest
            .folders
            .iter()
            .map(|f| {
                let linked = f
                    .linked_account_folder
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                PluginFolderContribution {
                    mailbox: PluginMailbox {
                        plugin_id: self.manifest.id.clone(),
                        folder_id: f.id.clone(),
                        name: f.name.clone(),
                        icon: f.icon.clone(),
                        linked_folder: linked,
                        empty_title: f
                            .empty_title
                            .clone()
                            .filter(|title| !title.trim().is_empty())
                            .unwrap_or_else(|| {
                                fill(&gettext("{folder} Is Empty"), &[("folder", &f.name)])
                            }),
                        empty_description: f.empty_description.clone().unwrap_or_default(),
                        accepts_drop: f.accepts_drop,
                        page: false,
                    },
                    hide_linked_account_folders: f.hide_linked_account_folders,
                }
            })
            .collect()
    }

    fn actions(&self, _config: &PluginConfig) -> Vec<PluginActionContribution> {
        self.manifest
            .actions
            .iter()
            .map(|a| PluginActionContribution {
                plugin_id: self.manifest.id.clone(),
                action_id: a.id.clone(),
                label: a.label.clone(),
                icon: a.icon.clone(),
            })
            .collect()
    }

    fn meeting_providers(&self, config: &PluginConfig) -> Vec<PluginMeetingProvider> {
        self.manifest
            .meeting_providers
            .iter()
            .map(|m| PluginMeetingProvider {
                plugin_id: self.manifest.id.clone(),
                id: m.id.clone(),
                name: m.name.clone(),
                link: MeetingLink::Command {
                    plugin_dir: self.dir.clone(),
                    command: m.create_command.clone(),
                    network: self.manifest.network,
                    settings: super::shown_settings(&self.settings_schema(), config),
                },
            })
            .collect()
    }

    fn on_drop(&self, input: &PluginDropInput) -> Vec<PluginHostAction> {
        let Some(folder) = self
            .manifest
            .folders
            .iter()
            .find(|f| f.id == input.folder_id)
        else {
            return Vec::new();
        };
        if let Some(cmd) = &folder.on_drop_command {
            return vec![self.command(&folder.id, cmd, None, &input.targets)];
        }
        let record = |targets: Vec<Target>, summary: &str| PluginHostAction::RecordItem {
            plugin_id: self.manifest.id.clone(),
            folder_id: folder.id.clone(),
            targets,
            status: "queued".into(),
            summary: summary.into(),
            detail_url: None,
        };
        // Declarative folder-only external plugin: if `linked_account_folder`
        // is set, route each dropped message into its account's matching folder;
        // otherwise record it directly in `plugin_items`.
        if let Some(linked) = folder
            .linked_account_folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (mut out, unmoved) = move_by_name(&input.targets, &input.accounts, linked);
            out.extend(
                unmoved
                    .into_iter()
                    .map(|(_, targets)| record(targets, &folder.name)),
            );
            return out;
        }
        vec![record(input.targets.clone(), "")]
    }

    fn on_action(&self, action_id: &str, input: &PluginDropInput) -> Vec<PluginHostAction> {
        let Some(action) = self.manifest.actions.iter().find(|a| a.id == action_id) else {
            return Vec::new();
        };
        if let Some(cmd) = &action.command {
            let folder_id = action.folder_id.clone().unwrap_or_default();
            return vec![self.command(&folder_id, cmd, Some(&action.id), &input.targets)];
        }
        if let Some(folder_id) = &action.folder_id {
            let mut forwarded = input.clone();
            forwarded.folder_id = folder_id.clone();
            return self.on_drop(&forwarded);
        }
        Vec::new()
    }
}

impl ExternalPlugin {
    fn command(
        &self,
        folder_id: &str,
        command: &str,
        action_id: Option<&str>,
        targets: &[Target],
    ) -> PluginHostAction {
        PluginHostAction::RunExternalCommand(ExternalCommand {
            plugin_id: self.manifest.id.clone(),
            folder_id: folder_id.to_string(),
            plugin_dir: self.dir.clone(),
            command: command.to_string(),
            action_id: action_id.map(str::to_string),
            network: self.manifest.network,
            targets: targets.to_vec(),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn write_plugin(dir: &Path, manifest: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    }

    #[test]
    fn discovery_follows_links_and_rejects_bad_manifests() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("block-unified");
        write_plugin(
            &good,
            r#"
id = "block-unified"
name = "Block Sender"
description = "Unified block sender drop folder"
version = "1.0.0"
author = "Someone"

[[folders]]
id = "queue"
name = "Block Sender"
linked_account_folder = "Block Sender"
hide_linked_account_folders = true

[[settings]]
key = "mode"
label = "Mode"
kind = "choice"
default = "b"
options = [["a", "A"], ["b", "B"]]
"#,
        );
        // Nix and GNU Stow install a plugin as a link to a folder elsewhere.
        let elsewhere = tempfile::tempdir().unwrap();
        write_plugin(
            &elsewhere.path().join("linked"),
            "id = \"linked\"\nname = \"Linked\"\n",
        );
        std::os::unix::fs::symlink(elsewhere.path().join("linked"), root.path().join("linked"))
            .unwrap();
        let bad = [
            (
                "evil",
                "id = \"evil\"\nname = \"Evil\"\n[[folders]]\nid = \"q\"\nname = \"Q\"\non_drop_command = \"../outside.sh\"\n",
            ),
            (
                "color",
                "id = \"color\"\nname = \"Color\"\n[[settings]]\nkey = \"c\"\nlabel = \"C\"\nkind = \"color\"\n",
            ),
            (
                "empty-choice",
                "id = \"empty-choice\"\nname = \"Empty\"\n[[settings]]\nkey = \"c\"\nlabel = \"C\"\nkind = \"choice\"\n",
            ),
            (
                "odd-default",
                "id = \"odd-default\"\nname = \"Odd\"\n[[settings]]\nkey = \"c\"\nlabel = \"C\"\nkind = \"choice\"\ndefault = \"z\"\noptions = [[\"a\", \"A\"]]\n",
            ),
        ];
        for (folder, manifest) in bad {
            write_plugin(&root.path().join(folder), manifest);
        }
        let mut huge = String::from("id = \"huge\"\nname = \"Huge\"\n");
        huge.push_str(&format!("description = \"{}\"\n", "x".repeat(70 * 1024)));
        write_plugin(&root.path().join("huge"), &huge);

        let found = discover(root.path());
        let ids: Vec<&str> = found.iter().map(|p| p.manifest.id.as_str()).collect();
        assert_eq!(ids, ["block-unified", "linked"]);
        let meta = found[0].meta();
        assert!(!meta.default_enabled, "external plugins must be opt-in");
        assert!(matches!(
            meta.kind,
            PluginKind::External {
                network: false,
                scripts: false,
                ..
            }
        ));

        // A plugin folder that is the home folder, or holds it, is refused.
        let manifest = good.join("plugin.toml");
        assert!(load_one(&good, &manifest, &good.canonicalize().unwrap()).is_err());
        assert!(load_one(&good, &manifest, &good.canonicalize().unwrap().join("me")).is_err());
        assert!(load_one(&good, &manifest, Path::new("/nowhere/home")).is_ok());
    }

    /// The template's `empty_title = ""` means the default title, not none.
    #[test]
    fn a_blank_empty_title_falls_back_to_the_default() {
        let root = tempfile::tempdir().unwrap();
        write_plugin(
            &root.path().join("paperless"),
            "id = \"paperless\"\nname = \"Paperless\"\n\
             [[folders]]\nid = \"queue\"\nname = \"Paperless\"\nempty_title = \"\"\n\
             [[folders]]\nid = \"blank\"\nname = \"Receipts\"\nempty_title = \" \"\n\
             [[folders]]\nid = \"own\"\nname = \"Own\"\nempty_title = \"All Filed\"\n",
        );
        let found = discover(root.path());
        let titles: Vec<String> = found[0]
            .folders(&PluginConfig::default())
            .into_iter()
            .map(|folder| folder.mailbox.empty_title)
            .collect();
        assert_eq!(
            titles,
            ["Paperless Is Empty", "Receipts Is Empty", "All Filed"]
        );
    }

    #[test]
    fn parse_response_reads_the_last_json_line() {
        let toast = |output: &str| parse_response(output).map(|r| r.toast);
        assert_eq!(toast("noise\n{\"toast\":\"x\"}\n"), Ok(Some("x".into())));
        assert_eq!(
            toast("{\"toast\":\"x\"}\nWARNING: y\n"),
            Ok(Some("x".into()))
        );
        assert_eq!(toast("{\n  \"toast\": \"x\"\n}\n"), Ok(Some("x".into())));
        assert_eq!(parse_response(""), Ok(CommandResponse::default()));
        assert_eq!(
            parse_response("WARNING: y\n"),
            Ok(CommandResponse::default())
        );
        assert!(parse_response("{\"toast\":5}").is_err());

        let link = |output: &str| parse_response(output).unwrap().detail_url;
        assert_eq!(
            link(r#"{"detail_url":"HTTPS://paperless.example/1"}"#).as_deref(),
            Some("HTTPS://paperless.example/1")
        );
        assert_eq!(
            link(r#"{"detail_url":"http://paperless.example/1"}"#).as_deref(),
            Some("http://paperless.example/1")
        );
        assert_eq!(link(r#"{"detail_url":"file:///etc/passwd"}"#), None);
        assert_eq!(link(r#"{"detail_url":"ssh://host"}"#), None);
    }

    #[test]
    fn a_run_gives_an_answer_or_a_reason() {
        let run = |output: &str, exit_code: Option<i32>, truncated: bool, timed_out: bool| {
            let run = sandbox::Run {
                output: output.into(),
                truncated,
                exit_code,
                timed_out,
            };
            answer(&run, LIMITS).map(|r| r.toast)
        };
        assert_eq!(
            run("", None, false, true),
            Err("The plugin ran past 30 seconds and was stopped".into())
        );
        assert_eq!(
            run("{\"toast\":\"x\"}", Some(0), true, false),
            Err("The plugin's answer was too long".into())
        );
        assert_eq!(
            run("starting\nno token\n\n", Some(2), false, false),
            Err("no token".into())
        );
        assert_eq!(
            run("", Some(2), false, false),
            Err("The plugin stopped with exit status 2".into())
        );
        assert_eq!(
            run("", None, false, false),
            Err("The plugin stopped with exit status ?".into())
        );
        assert_eq!(
            run(
                "log line\n{\"toast\":\"x\"}\nlog line\n",
                Some(0),
                false,
                false
            ),
            Ok(Some("x".into()))
        );
    }

    #[test]
    fn actions_report_their_id() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("paperless");
        write_plugin(
            &dir,
            r#"
id = "paperless"
name = "Paperless"
network = true

[[actions]]
id = "file"
label = "Send to Paperless"
command = "file.sh"
folder_id = "queue"
"#,
        );
        std::fs::write(dir.join("file.sh"), "#!/bin/sh\n").unwrap();
        let found = discover(root.path());
        let plugin = &found[0];
        assert!(matches!(
            plugin.meta().kind,
            PluginKind::External {
                network: true,
                scripts: true,
                ..
            }
        ));
        let input = PluginDropInput {
            folder_id: String::new(),
            targets: vec![Target::thread(1, "t1")],
            accounts: Vec::new(),
            config: PluginConfig::default(),
        };
        assert_eq!(
            plugin.on_action("file", &input),
            vec![PluginHostAction::RunExternalCommand(ExternalCommand {
                plugin_id: "paperless".into(),
                folder_id: "queue".into(),
                plugin_dir: dir.canonicalize().unwrap(),
                command: "file.sh".into(),
                action_id: Some("file".into()),
                network: true,
                targets: vec![Target::thread(1, "t1")],
            })]
        );
    }

    #[test]
    fn a_meeting_provider_needs_a_command_inside_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("jitsi");
        write_plugin(
            &good,
            r#"
id = "jitsi"
name = "Jitsi"
network = true

[[meeting_providers]]
id = "new-room"
name = "New Jitsi Room"
create_command = "make_meeting.sh"

[[settings]]
key = "server"
label = "Server"
"#,
        );
        std::fs::write(good.join("make_meeting.sh"), "#!/bin/sh\n").unwrap();
        let provider = |id: &str, name: &str, command: &str| {
            format!(
                "[[meeting_providers]]\nid = \"{id}\"\nname = \"{name}\"\ncreate_command = \"{command}\"\n"
            )
        };
        let bad = [
            (
                "no-command",
                "[[meeting_providers]]\nid = \"room\"\nname = \"Room\"\n".to_string(),
            ),
            ("outside", provider("room", "Room", "../x.sh")),
            ("missing", provider("room", "Room", "nowhere.sh")),
            ("bad-slug", provider("Room", "Room", "make.sh")),
            ("no-name", provider("room", " ", "make.sh")),
            (
                "twice",
                provider("room", "Room", "make.sh") + &provider("room", "Other", "make.sh"),
            ),
        ];
        for (folder, providers) in bad {
            let dir = root.path().join(folder);
            write_plugin(
                &dir,
                &format!("id = \"{folder}\"\nname = \"{folder}\"\n{providers}"),
            );
            std::fs::write(dir.join("make.sh"), "#!/bin/sh\n").unwrap();
        }

        let found = discover(root.path());
        let ids: Vec<&str> = found.iter().map(|p| p.manifest.id.as_str()).collect();
        assert_eq!(ids, ["jitsi"]);
        let plugin = &found[0];
        assert!(matches!(
            plugin.meta().kind,
            PluginKind::External { scripts: true, .. }
        ));
        let config = PluginConfig {
            enabled: Some(true),
            network: true,
            values: BTreeMap::from([("server".to_string(), "meet.jit.si".to_string())]),
            ..Default::default()
        };
        assert_eq!(
            plugin.meeting_providers(&config),
            vec![PluginMeetingProvider {
                plugin_id: "jitsi".into(),
                id: "new-room".into(),
                name: "New Jitsi Room".into(),
                link: MeetingLink::Command {
                    plugin_dir: good.canonicalize().unwrap(),
                    command: "make_meeting.sh".into(),
                    network: true,
                    settings: config.values.clone(),
                },
            }]
        );
    }

    /// A meeting command gets the event and answers a link, through the
    /// same jail as a drop.
    #[tokio::test]
    async fn a_meeting_command_answers_a_link() {
        let payload = |meeting: Option<MeetingPayload>| CommandPayload {
            event: if meeting.is_some() { "meeting" } else { "drop" }.into(),
            plugin_id: "jitsi".into(),
            folder_id: "new-room".into(),
            action_id: None,
            settings: BTreeMap::new(),
            messages: Vec::new(),
            meeting,
        };
        let drop = serde_json::to_string(&payload(None)).unwrap();
        assert!(!drop.contains("\"meeting\""), "{drop}");
        let meeting = payload(Some(MeetingPayload {
            title: "Roadmap sync".into(),
            start: 1_790_000_000_000,
            end: 1_790_003_600_000,
            zone: "Europe/Lisbon".into(),
            all_day: false,
        }));

        if sandbox::for_tests().is_none() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("make_meeting.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
input=$(cat)
case "$input" in *'"event":"meeting"'*'"title":"Roadmap sync"'*) ;; *) exit 3 ;; esac
echo '{"url":"https://meet.jit.si/new-room"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = root.path().canonicalize().unwrap();
        let resp = run_command(&dir, "make_meeting.sh", false, &meeting)
            .await
            .unwrap();
        assert_eq!(resp.url.as_deref(), Some("https://meet.jit.si/new-room"));
    }

    /// Runs a real script in bubblewrap, which proves the jail's wiring:
    /// the payload arrives, the answer is read past stderr noise, and the
    /// script sees a fresh home, no session bus and a read-only folder.
    #[tokio::test]
    async fn runs_external_script_in_its_jail() {
        if sandbox::for_tests().is_none() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("handle.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
grep -q '"event":"action"' || exit 3
echo noise >&2
printf '{"toast":"%s %s %s","triage":"archive","status":"done","summary":"Sent to Paperless"}\n' "$HOME" "${DBUS_SESSION_BUS_ADDRESS:-none}" "$(touch x 2>/dev/null && echo rw || echo ro)"
echo more noise >&2
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let payload = CommandPayload {
            event: "action".into(),
            plugin_id: "paperless".into(),
            folder_id: "queue".into(),
            action_id: Some("file".into()),
            settings: BTreeMap::new(),
            messages: vec![PayloadMessage {
                account_id: 1,
                account_email: "me@example.com".into(),
                thread_id: "t1".into(),
                message_id: Some("m1".into()),
                subject: "Receipt".into(),
                from: "shop@example.com".into(),
                snippet: "Total $10".into(),
                date: 1000,
            }],
            meeting: None,
        };
        let dir = root.path().canonicalize().unwrap();
        let resp = run_command(&dir, "handle.sh", false, &payload)
            .await
            .unwrap();
        assert_eq!(resp.toast.as_deref(), Some("/work none ro"));
        assert_eq!(resp.triage.as_deref(), Some("archive"));
        assert_eq!(resp.status.as_deref(), Some("done"));
        assert_eq!(resp.summary.as_deref(), Some("Sent to Paperless"));
        assert!(!dir.join("x").exists());
    }
}
