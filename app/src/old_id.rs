//! Carries a person's desktop choices over from an ID Penguin Mail had
//! before the running one. The login item, the default mail handler, a
//! launcher of the person's own and the dock all name the desktop file, and
//! an upgrade renames that file.
//! install-files.sh does the same for a tarball, but a .deb upgrade runs as
//! root and cannot reach anyone's home folder, so the app does it on start.

use std::path::{Path, PathBuf};

use crate::APP_ID;
use mailrs_client::packaging::{BUILT_FOR, Packaging};

const OLD_ID: &str = "dev.penguinmail.PenguinMail";
/// The upstream ID a NorviTech OS copy replaces.
const UPSTREAM_ID: &str = "io.github.c9dev.PenguinMail";
/// The ID Mailbox had before it was published as `com.norvitech.Mailbox`.
const NORVI_OLD_ID: &str = "dev.norvi.PenguinMail";

/// Runs the carry-over for this copy when it applies. Only the .deb and
/// the tarball ever shipped the old ID, and a copy run from a build tree
/// installs no desktop file, so pointing the mail handler at one would
/// leave `mailto:` links with no handler at all. A NorviTech OS copy
/// carries the upstream ID's choices over the same way.
pub fn carry_over_on_start() {
    let old_ids: &[&str] = match BUILT_FOR {
        Packaging::Native => &[OLD_ID],
        Packaging::Norvi => &[NORVI_OLD_ID, UPSTREAM_ID, OLD_ID],
        _ => return,
    };
    let data_home = gtk::glib::user_data_dir();
    let mut data_dirs = vec![data_home.clone()];
    data_dirs.extend(gtk::glib::system_data_dirs());
    let config = gtk::glib::user_config_dir();
    for old_id in old_ids {
        if carry_over(&config, &data_home, &data_dirs, old_id) {
            dock_favourite(old_id);
        }
    }
}

/// Moves the login item and the person's own launcher to the new name and
/// points `mimeapps.list` at the new desktop file, once one of `data_dirs`
/// holds that file. `config` is the XDG config folder, `~/.config`, and
/// `data_home` the person's own data folder, `~/.local/share`. Answers
/// whether the new desktop file was there to carry over to.
fn carry_over(config: &Path, data_home: &Path, data_dirs: &[PathBuf], old_id: &str) -> bool {
    let desktop = format!("{APP_ID}.desktop");
    if !data_dirs
        .iter()
        .any(|dir| dir.join("applications").join(&desktop).is_file())
    {
        return false;
    }
    if let Err(err) = login_item(config, old_id) {
        tracing::warn!(error = %err, "could not move the login item to the new name");
    }
    if let Err(err) = mail_handler(config, old_id) {
        tracing::warn!(error = %err, "could not move the mail handler to the new name");
    }
    if let Err(err) = own_launcher(data_home, old_id) {
        tracing::warn!(error = %err, "could not move the person's own launcher to the new name");
    }
    true
}

/// A launcher of the person's own under the old name, such as the copy an
/// icon chooser leaves in `~/.local/share/applications`, moves to the new
/// name, where it shadows the installed one as it did before. When both
/// exist the new one wins.
fn own_launcher(data_home: &Path, old_id: &str) -> std::io::Result<()> {
    let folder = data_home.join("applications");
    let old = folder.join(format!("{old_id}.desktop"));
    let Ok(text) = std::fs::read_to_string(&old) else {
        return Ok(());
    };
    let new = folder.join(format!("{APP_ID}.desktop"));
    if !new.exists() {
        replace_file(&new, &renamed_launcher(&text, old_id))?;
    }
    std::fs::remove_file(&old)
}

/// `text` with each value that is the old ID itself, as the window class
/// and the stock icon are, now the new one. A value that only starts with
/// it, such as the name of an icon the person picked, is theirs and stays.
fn renamed_launcher(text: &str, old_id: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches(['\n', '\r']);
            let ending = &line[body.len()..];
            let entry = !body.trim_start().starts_with(['#', '[']);
            match body.split_once('=') {
                Some((key, value)) if entry && value.trim() == old_id => {
                    format!("{key}={APP_ID}{ending}")
                }
                _ => line.to_string(),
            }
        })
        .collect()
}

/// The dock keeps its launchers by desktop file name, in GNOME Shell's
/// `favorite-apps`. The old name gives way to the new one in its place, or
/// goes when the new one is already there. Nothing happens where GNOME
/// Shell's settings are not installed.
fn dock_favourite(old_id: &str) {
    use gtk::gio::prelude::*;
    let Some(schemas) = gtk::gio::SettingsSchemaSource::default() else {
        return;
    };
    if schemas.lookup("org.gnome.shell", true).is_none() {
        return;
    }
    let settings = gtk::gio::Settings::new("org.gnome.shell");
    let favourites: Vec<String> = settings
        .strv("favorite-apps")
        .iter()
        .map(|item| item.to_string())
        .collect();
    let Some(changed) = renamed_favourites(&favourites, old_id) else {
        return;
    };
    let names: Vec<&str> = changed.iter().map(String::as_str).collect();
    if let Err(err) = settings.set_strv("favorite-apps", names.as_slice()) {
        tracing::warn!(error = %err, "could not move the dock's launcher to the new name");
    }
}

/// `favourites` with the old desktop file's name replaced in its place by
/// the new one, or dropped when the new one is already among them. None
/// when the old name is not there.
fn renamed_favourites(favourites: &[String], old_id: &str) -> Option<Vec<String>> {
    let (old, new) = (format!("{old_id}.desktop"), format!("{APP_ID}.desktop"));
    if !favourites.contains(&old) {
        return None;
    }
    let has_new = favourites.contains(&new);
    Some(
        favourites
            .iter()
            .filter_map(|item| match *item == old {
                true => (!has_new).then(|| new.clone()),
                false => Some(item.clone()),
            })
            .collect(),
    )
}

/// A login item under the old name keeps whatever the person chose, on or
/// off, under the new one. When both exist the new one wins.
fn login_item(config: &Path, old_id: &str) -> std::io::Result<()> {
    let folder = config.join("autostart");
    let old = folder.join(format!("{old_id}.desktop"));
    let Ok(text) = std::fs::read_to_string(&old) else {
        return Ok(());
    };
    let new = folder.join(format!("{APP_ID}.desktop"));
    if !new.exists() {
        replace_file(&new, &text.replace(old_id, APP_ID))?;
    }
    std::fs::remove_file(&old)
}

/// `xdg-mime default` writes the desktop file's name into `mimeapps.list`,
/// and a name with no file behind it leaves `mailto:` links with no handler.
fn mail_handler(config: &Path, old_id: &str) -> std::io::Result<()> {
    let list = config.join("mimeapps.list");
    let Ok(text) = std::fs::read_to_string(&list) else {
        return Ok(());
    };
    match renamed_handlers(&text, old_id) {
        Some(changed) => replace_file(&list, &changed),
        None => Ok(()),
    }
}

/// `text` with the old desktop file's name replaced in the values of its
/// entries, or None when no entry names it. Comments, section headers and
/// every other line stay as they were, down to their line endings.
fn renamed_handlers(text: &str, old_id: &str) -> Option<String> {
    let (old, new) = (format!("{old_id}.desktop"), format!("{APP_ID}.desktop"));
    let mut changed = false;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|line| {
            let entry = !line.trim_start().starts_with(['#', '[']);
            match line.split_once('=') {
                Some((key, value)) if entry && value.contains(&old) => {
                    changed = true;
                    format!("{key}={}", value.replace(&old, &new))
                }
                _ => line.to_string(),
            }
        })
        .collect();
    changed.then(|| lines.concat())
}

/// Writes `contents` to `path` by writing a file beside it and renaming it
/// over, so a crash halfway leaves the old file whole. A symlink is
/// followed and its target written, so a person who keeps these files in a
/// dotfiles checkout keeps the link.
fn replace_file(path: &Path, contents: &str) -> std::io::Result<()> {
    let target = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let name = target
        .file_name()
        .ok_or_else(|| std::io::Error::other("the path names no file"))?
        .to_string_lossy();
    let staged = target.with_file_name(format!(".{name}.penguin-mail-{}", std::process::id()));
    let written = std::fs::write(&staged, contents).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&staged, meta.permissions())?;
        }
        std::fs::rename(&staged, &target)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGIN_ITEM: &str = "[Desktop Entry]\nType=Application\nName=Penguin Mail\n\
        Exec=/usr/bin/penguin-mail --background\nIcon=dev.penguinmail.PenguinMail\n\
        NoDisplay=true\nX-GNOME-Autostart-enabled=false\n";

    /// A data folder holding the new desktop file, as an installed copy has.
    fn installed() -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        let apps = data.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join(format!("{APP_ID}.desktop")), "").unwrap();
        data
    }

    fn run(config: &Path, data: &tempfile::TempDir) {
        carry_over(config, data.path(), &[data.path().to_path_buf()], OLD_ID);
    }

    #[test]
    fn a_launcher_of_ones_own_moves_and_keeps_its_chosen_icon() {
        let old = "[Desktop Entry]\nName=Mailbox\nExec=penguin-mail %u\n\
            Icon=dev.penguinmail.PenguinMail-waves-round\n\
            StartupWMClass=dev.penguinmail.PenguinMail\r\n";
        let moved = renamed_launcher(old, OLD_ID);
        assert!(
            moved.contains("Icon=dev.penguinmail.PenguinMail-waves-round\n"),
            "{moved}"
        );
        assert!(
            moved.contains(&format!("StartupWMClass={APP_ID}\r\n")),
            "{moved}"
        );
        let data = installed();
        let apps = data.path().join("applications");
        std::fs::write(apps.join(format!("{OLD_ID}.desktop")), old).unwrap();
        std::fs::remove_file(apps.join(format!("{APP_ID}.desktop"))).unwrap();
        own_launcher(data.path(), OLD_ID).unwrap();
        assert!(!apps.join(format!("{OLD_ID}.desktop")).exists());
        let kept = std::fs::read_to_string(apps.join(format!("{APP_ID}.desktop"))).unwrap();
        assert_eq!(kept, moved);
    }

    #[test]
    fn an_own_launcher_already_under_the_new_name_wins() {
        let data = tempfile::tempdir().unwrap();
        let apps = data.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join(format!("{OLD_ID}.desktop")), "old").unwrap();
        std::fs::write(apps.join(format!("{APP_ID}.desktop")), "new").unwrap();
        own_launcher(data.path(), OLD_ID).unwrap();
        assert!(!apps.join(format!("{OLD_ID}.desktop")).exists());
        assert_eq!(
            std::fs::read_to_string(apps.join(format!("{APP_ID}.desktop"))).unwrap(),
            "new"
        );
    }

    #[test]
    fn the_dock_keeps_its_place_for_the_new_name() {
        let old = format!("{OLD_ID}.desktop");
        let new = format!("{APP_ID}.desktop");
        let dock = vec![
            "files.desktop".to_string(),
            old.clone(),
            "web.desktop".to_string(),
        ];
        assert_eq!(
            renamed_favourites(&dock, OLD_ID),
            Some(vec![
                "files.desktop".to_string(),
                new.clone(),
                "web.desktop".to_string()
            ])
        );
        let both = vec![new.clone(), old.clone()];
        assert_eq!(
            renamed_favourites(&both, OLD_ID),
            Some(vec![new]),
            "no second launcher"
        );
        assert_eq!(
            renamed_favourites(&["files.desktop".to_string()], OLD_ID),
            None
        );
    }

    #[test]
    fn a_login_item_moves_to_the_new_name_and_keeps_its_choice() {
        let config = tempfile::tempdir().unwrap();
        let folder = config.path().join("autostart");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("dev.penguinmail.PenguinMail.desktop"),
            LOGIN_ITEM,
        )
        .unwrap();
        run(config.path(), &installed());
        assert!(!folder.join("dev.penguinmail.PenguinMail.desktop").exists());
        let moved = std::fs::read_to_string(folder.join(format!("{APP_ID}.desktop"))).unwrap();
        assert!(moved.contains(&format!("Icon={APP_ID}\n")), "{moved}");
        assert!(moved.contains("X-GNOME-Autostart-enabled=false"), "{moved}");
        assert!(
            moved.contains("Exec=/usr/bin/penguin-mail --background"),
            "{moved}"
        );
    }

    #[test]
    fn a_login_item_already_under_the_new_name_wins() {
        let config = tempfile::tempdir().unwrap();
        let folder = config.path().join("autostart");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("dev.penguinmail.PenguinMail.desktop"),
            LOGIN_ITEM,
        )
        .unwrap();
        std::fs::write(folder.join(format!("{APP_ID}.desktop")), "new").unwrap();
        run(config.path(), &installed());
        assert!(!folder.join("dev.penguinmail.PenguinMail.desktop").exists());
        assert_eq!(
            std::fs::read_to_string(folder.join(format!("{APP_ID}.desktop"))).unwrap(),
            "new"
        );
    }

    #[test]
    fn the_mail_handler_follows_the_new_desktop_file_and_nothing_else_moves() {
        let config = tempfile::tempdir().unwrap();
        let list = config.path().join("mimeapps.list");
        let before = "# Set by dev.penguinmail.PenguinMail.desktop in 2025\r\n\
            [Default Applications]\r\n\
            x-scheme-handler/mailto=dev.penguinmail.PenguinMail.desktop\r\n\
            text/html=firefox.desktop\r\n\
            \r\n\
            [Added Associations]\n\
            x-scheme-handler/mailto=dev.penguinmail.PenguinMail.desktop;thunderbird.desktop;\n";
        std::fs::write(&list, before).unwrap();
        run(config.path(), &installed());
        assert_eq!(
            std::fs::read_to_string(&list).unwrap(),
            format!(
                "# Set by dev.penguinmail.PenguinMail.desktop in 2025\r\n\
            [Default Applications]\r\n\
            x-scheme-handler/mailto={APP_ID}.desktop\r\n\
            text/html=firefox.desktop\r\n\
            \r\n\
            [Added Associations]\n\
            x-scheme-handler/mailto={APP_ID}.desktop;thunderbird.desktop;\n"
            )
        );
        let left: Vec<_> = std::fs::read_dir(config.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("mimeapps.list")]);
    }

    #[test]
    fn a_copy_with_no_new_desktop_file_changes_nothing() {
        let config = tempfile::tempdir().unwrap();
        let folder = config.path().join("autostart");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("dev.penguinmail.PenguinMail.desktop"),
            LOGIN_ITEM,
        )
        .unwrap();
        let list = config.path().join("mimeapps.list");
        let text =
            "[Default Applications]\nx-scheme-handler/mailto=dev.penguinmail.PenguinMail.desktop\n";
        std::fs::write(&list, text).unwrap();
        // A build tree: the data folders hold no new desktop file.
        let empty = tempfile::tempdir().unwrap();
        run(config.path(), &empty);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), text);
        assert!(folder.join("dev.penguinmail.PenguinMail.desktop").exists());
        assert!(!folder.join(format!("{APP_ID}.desktop")).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_mail_handler_list_stays_a_symlink() {
        let config = tempfile::tempdir().unwrap();
        let dotfiles = tempfile::tempdir().unwrap();
        let real = dotfiles.path().join("mimeapps.list");
        std::fs::write(
            &real,
            "[Default Applications]\nx-scheme-handler/mailto=dev.penguinmail.PenguinMail.desktop\n",
        )
        .unwrap();
        let link = config.path().join("mimeapps.list");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        run(config.path(), &installed());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            format!("[Default Applications]\nx-scheme-handler/mailto={APP_ID}.desktop\n")
        );
    }

    #[test]
    fn nothing_to_carry_over_changes_nothing() {
        let config = tempfile::tempdir().unwrap();
        run(config.path(), &installed());
        assert_eq!(std::fs::read_dir(config.path()).unwrap().count(), 0);
    }

    /// A NorviTech copy starts from the choices made under the IDs it had
    /// before, Mailbox's own earlier one and upstream's: the login item, the
    /// mail handler and the person's own launcher move to this copy's
    /// desktop file.
    #[cfg(feature = "packaging-norvi")]
    #[test]
    fn earlier_ids_choices_move_to_the_mailbox_name() {
        assert_eq!(APP_ID, "com.norvitech.Mailbox");
        for old_id in [NORVI_OLD_ID, UPSTREAM_ID] {
            let config = tempfile::tempdir().unwrap();
            let folder = config.path().join("autostart");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join(format!("{old_id}.desktop")),
                LOGIN_ITEM.replace(
                    "Icon=dev.penguinmail.PenguinMail",
                    &format!("Icon={old_id}"),
                ),
            )
            .unwrap();
            let list = config.path().join("mimeapps.list");
            std::fs::write(
                &list,
                format!("[Default Applications]\nx-scheme-handler/mailto={old_id}.desktop\n"),
            )
            .unwrap();
            let data = installed();
            let apps = data.path().join("applications");
            std::fs::write(
                apps.join(format!("{old_id}.desktop")),
                format!("[Desktop Entry]\nIcon={old_id}-waves-round\nStartupWMClass={old_id}\n"),
            )
            .unwrap();
            std::fs::remove_file(apps.join("com.norvitech.Mailbox.desktop")).unwrap();
            let system = installed();
            assert!(carry_over(
                config.path(),
                data.path(),
                &[data.path().to_path_buf(), system.path().to_path_buf()],
                old_id,
            ));
            assert!(!folder.join(format!("{old_id}.desktop")).exists());
            let moved =
                std::fs::read_to_string(folder.join("com.norvitech.Mailbox.desktop")).unwrap();
            assert!(moved.contains("Icon=com.norvitech.Mailbox\n"), "{moved}");
            assert_eq!(
                std::fs::read_to_string(&list).unwrap(),
                "[Default Applications]\nx-scheme-handler/mailto=com.norvitech.Mailbox.desktop\n"
            );
            let own = std::fs::read_to_string(apps.join("com.norvitech.Mailbox.desktop")).unwrap();
            assert!(
                own.contains(&format!("Icon={old_id}-waves-round\n")),
                "{own}"
            );
            assert!(
                own.contains("StartupWMClass=com.norvitech.Mailbox\n"),
                "{own}"
            );
        }
    }
}
