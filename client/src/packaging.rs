//! The kind of package this binary was built for, chosen at build time with
//! a cargo feature: `packaging-rpm`, `packaging-debian`, `packaging-arch`,
//! `packaging-flatpak`, `packaging-snap`, `packaging-nix`,
//! `packaging-appimage` or `packaging-norvi`, and none for the Ubuntu .deb,
//! the tarball and a build from source. It decides who installs new versions
//! and whether skill scripts can run.

use mailrs_domain::translate::gettext;

#[cfg(all(
    feature = "packaging-appimage",
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))
))]
compile_error!("the AppImage package requires x86_64 or aarch64 Linux");

#[cfg(any(
    all(
        feature = "packaging-appimage",
        any(
            feature = "packaging-rpm",
            feature = "packaging-debian",
            feature = "packaging-arch",
            feature = "packaging-nix",
            feature = "packaging-flatpak",
            feature = "packaging-snap"
        )
    ),
    all(
        feature = "packaging-debian",
        any(
            feature = "packaging-rpm",
            feature = "packaging-arch",
            feature = "packaging-nix",
            feature = "packaging-flatpak",
            feature = "packaging-snap"
        )
    ),
    all(feature = "packaging-rpm", feature = "packaging-arch"),
    all(feature = "packaging-rpm", feature = "packaging-flatpak"),
    all(feature = "packaging-rpm", feature = "packaging-snap"),
    all(feature = "packaging-arch", feature = "packaging-flatpak"),
    all(feature = "packaging-arch", feature = "packaging-snap"),
    all(feature = "packaging-flatpak", feature = "packaging-snap"),
    all(feature = "packaging-nix", feature = "packaging-rpm"),
    all(feature = "packaging-nix", feature = "packaging-arch"),
    all(feature = "packaging-nix", feature = "packaging-flatpak"),
    all(feature = "packaging-nix", feature = "packaging-snap"),
    all(
        feature = "packaging-norvi",
        any(
            feature = "packaging-rpm",
            feature = "packaging-debian",
            feature = "packaging-arch",
            feature = "packaging-nix",
            feature = "packaging-flatpak",
            feature = "packaging-snap",
            feature = "packaging-appimage"
        )
    ),
))]
compile_error!("a build is for one kind of package; pick one packaging-* feature");

/// The NorviTech OS build's name and lettering. `scripts/norvi-wordmark.py`
/// draws the lettering, and `debian/rules` gives the launcher and the
/// software centre the same name.
#[cfg(feature = "packaging-norvi")]
pub const NORVI_BRAND: mailrs_domain::brand::Brand = mailrs_domain::brand::Brand {
    name: "Mailbox",
    wordmark: include_str!("../../app/data/norvi/wordmark.svg"),
    forms: include_str!("../../app/data/norvi/name-forms.tsv"),
    releases: "github.com/spencernorton/mailbox/releases",
    website: MAILBOX_LINKS.website,
};

/// Where a build's own links lead: who makes it, its source, its site,
/// its donations, and the guides its help buttons open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Links {
    /// Who makes this build, as the About window names them.
    pub developer: &'static str,
    pub developer_site: &'static str,
    /// The source repository, which holds the changelog, the issues, the
    /// licence and the releases.
    pub repository: &'static str,
    /// The product's own page.
    pub website: &'static str,
    pub donate: &'static str,
    /// The setup guide, whose sections help links open by their anchors.
    pub setup_guide: &'static str,
    /// The help for the setup of a Google project of the person's own,
    /// whose six steps are at `#step-1` to `#step-6`.
    pub own_project_help: &'static str,
    /// The name the assistant's web requests give before the version.
    pub agent: &'static str,
}

/// Penguin Mail's links, for every build but Mailbox.
pub const PENGUIN_MAIL_LINKS: Links = Links {
    developer: "Pivotd",
    developer_site: "https://pivotd.com",
    repository: "https://github.com/c9dev/penguin-mail",
    website: "https://github.com/c9dev/penguin-mail",
    donate: "https://github.com/sponsors/g0shed",
    setup_guide: "https://github.com/c9dev/penguin-mail/blob/main/docs/setup.md",
    own_project_help: "https://penguin-mail.com/help/gmail-own-project",
    agent: "PenguinMail",
};

/// Mailbox's links: NorviTech's site and the Mailbox repository.
pub const MAILBOX_LINKS: Links = Links {
    developer: "NorviTech",
    developer_site: "https://norvitech.com",
    repository: "https://github.com/spencernorton/mailbox",
    website: "https://norvitech.com/mailbox/",
    donate: "https://buy.stripe.com/8x26oH2U44f65TRe574wM04",
    setup_guide: "https://github.com/spencernorton/mailbox/blob/main/docs/setup.md",
    own_project_help: "https://github.com/spencernorton/mailbox/blob/main/docs/gmail-own-project.md",
    agent: "Mailbox",
};

/// This build's links.
pub const LINKS: Links = if cfg!(feature = "packaging-norvi") {
    MAILBOX_LINKS
} else {
    PENGUIN_MAIL_LINKS
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packaging {
    /// The Ubuntu .deb, the tarball, or `scripts/install.sh`.
    Native,
    /// The .deb built on Debian 13, whose libraries the apt repository's
    /// Ubuntu builds cannot run on.
    Debian,
    Rpm,
    Arch,
    Flatpak,
    Snap,
    Nix,
    AppImage,
    /// Mailbox, NorviTech's .deb: `com.norvitech.Mailbox`, updated by APT.
    Norvi,
}

/// Who installs new versions of a package that does not update itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatedBy {
    /// A new .deb from the releases page, by hand.
    Deb,
    Dnf,
    Pacman,
    Flatpak,
    SnapStore,
    Nix,
    AppImage,
    /// The NorviTech APT repository.
    Apt,
}

pub const BUILT_FOR: Packaging = if cfg!(feature = "packaging-rpm") {
    Packaging::Rpm
} else if cfg!(feature = "packaging-debian") {
    Packaging::Debian
} else if cfg!(feature = "packaging-arch") {
    Packaging::Arch
} else if cfg!(feature = "packaging-flatpak") {
    Packaging::Flatpak
} else if cfg!(feature = "packaging-snap") {
    Packaging::Snap
} else if cfg!(feature = "packaging-nix") {
    Packaging::Nix
} else if cfg!(feature = "packaging-appimage") {
    Packaging::AppImage
} else if cfg!(feature = "packaging-norvi") {
    Packaging::Norvi
} else {
    Packaging::Native
};

/// What sets one package apart, in one table so a new package kind is
/// one row.
struct Traits {
    updated_by: Option<UpdatedBy>,
    /// The sandbox the whole app runs in, by its product name.
    sandbox: Option<&'static str>,
}

impl Packaging {
    const fn traits(self) -> Traits {
        let (updated_by, sandbox) = match self {
            Packaging::Native => (None, None),
            Packaging::Debian => (Some(UpdatedBy::Deb), None),
            Packaging::Rpm => (Some(UpdatedBy::Dnf), None),
            Packaging::Arch => (Some(UpdatedBy::Pacman), None),
            Packaging::Flatpak => (Some(UpdatedBy::Flatpak), Some("Flatpak")),
            Packaging::Snap => (Some(UpdatedBy::SnapStore), Some("Snap")),
            Packaging::Nix => (Some(UpdatedBy::Nix), None),
            Packaging::AppImage => (Some(UpdatedBy::AppImage), None),
            Packaging::Norvi => (Some(UpdatedBy::Apt), None),
        };
        Traits {
            updated_by,
            sandbox,
        }
    }

    /// Who installs new versions, when the app does not.
    pub fn updated_by(self) -> Option<UpdatedBy> {
        self.traits().updated_by
    }

    /// The sandbox Flatpak or a snap puts the whole app in.
    pub fn sandbox_name(self) -> Option<&'static str> {
        self.traits().sandbox
    }

    /// Skill scripts run under bubblewrap, which cannot start inside the
    /// sandbox Flatpak or a strict snap already puts the app in. Running
    /// them without one would hand a skill the person's mail and keys, so
    /// skills stay off there.
    pub fn runs_skills(self) -> bool {
        self.sandbox_name().is_none()
    }
}

impl UpdatedBy {
    /// The line Preferences and the About window show in place of the
    /// update controls.
    pub fn line(self) -> String {
        match self {
            UpdatedBy::Deb => gettext("Download a new .deb to update"),
            UpdatedBy::Dnf => gettext("Updates come from dnf"),
            UpdatedBy::Pacman => gettext("Updates come from pacman"),
            UpdatedBy::Flatpak => gettext("Updates come from Flatpak"),
            UpdatedBy::SnapStore => gettext("Updates come from the Snap Store"),
            UpdatedBy::Nix => gettext("Updates come from Nix"),
            UpdatedBy::AppImage => gettext("Download a new AppImage to update"),
            UpdatedBy::Apt => gettext("Updates come from APT"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_uses_its_own_links() {
        let expected = if cfg!(feature = "packaging-norvi") {
            MAILBOX_LINKS
        } else {
            PENGUIN_MAIL_LINKS
        };
        assert_eq!(LINKS, expected);
    }

    /// Mailbox sends its people to its own project and to NorviTech, never
    /// to Penguin Mail's issues, donations or help.
    #[test]
    fn mailbox_links_lead_to_mailbox() {
        let Links {
            developer,
            developer_site,
            repository,
            website,
            donate,
            setup_guide,
            own_project_help,
            agent,
        } = MAILBOX_LINKS;
        assert_eq!((developer, agent), ("NorviTech", "Mailbox"));
        for link in [
            developer_site,
            repository,
            website,
            donate,
            setup_guide,
            own_project_help,
        ] {
            assert!(link.starts_with("https://"), "{link}");
            for upstream in ["c9dev", "penguin-mail", "pivotd", "g0shed"] {
                assert!(!link.contains(upstream), "{link} names {upstream}");
            }
        }
        for guide in [setup_guide, own_project_help] {
            assert!(
                guide.starts_with(&format!("{repository}/blob/main/docs/")),
                "{guide}"
            );
            assert!(
                !guide.contains('#'),
                "help links add their own anchor: {guide}"
            );
        }
    }

    /// The help buttons of the own project setup open `#step-1` to
    /// `#step-6` of Mailbox's guide, which has an anchor for each.
    #[test]
    fn the_gmail_guide_holds_every_step_the_setup_opens() {
        assert!(
            MAILBOX_LINKS
                .own_project_help
                .ends_with("/blob/main/docs/gmail-own-project.md"),
            "{}",
            MAILBOX_LINKS.own_project_help
        );
        let guide = include_str!("../../docs/gmail-own-project.md");
        for n in 1..=6 {
            assert!(crate::own_project::Step::of_number(n).is_some(), "step {n}");
            let anchor = format!("<a id=\"step-{n}\"></a>");
            assert!(guide.contains(&anchor), "the guide lacks {anchor}");
        }
        assert!(crate::own_project::Step::of_number(7).is_none());
    }

    /// debian/rules gives the software centre listing the links the About
    /// window opens, so the two say the same.
    #[test]
    fn the_package_listing_takes_mailboxs_links() {
        let rules = include_str!("../../debian/rules");
        let issues = format!("{}/issues", MAILBOX_LINKS.repository);
        for (kind, url) in [
            ("homepage", MAILBOX_LINKS.website),
            ("bugtracker", issues.as_str()),
            ("help", MAILBOX_LINKS.setup_guide),
            ("vcs-browser", MAILBOX_LINKS.repository),
            ("donation", MAILBOX_LINKS.donate),
        ] {
            let line = format!("<url type=\"{kind}\">{url}</url>");
            assert!(rules.contains(&line), "debian/rules lacks {line}");
        }
        let developer = format!("<name translate=\"no\">{}</name>", MAILBOX_LINKS.developer);
        assert!(rules.contains(&developer), "debian/rules lacks {developer}");
    }

    /// debian/rules takes the listing's screenshots from this repository,
    /// where each one is a file, with Mailbox's own inbox in place of
    /// Penguin Mail's.
    #[test]
    fn the_package_listing_shows_mailboxs_screenshots() {
        let rules = include_str!("../../debian/rules");
        let listing = include_str!("../../app/data/io.github.c9dev.PenguinMail.metainfo.xml");
        let theirs = "https://raw.githubusercontent.com/c9dev/penguin-mail/main/";
        let ours = "https://raw.githubusercontent.com/spencernorton/mailbox/main/";
        let every = format!("s|{theirs}|{ours}|");
        assert!(rules.contains(&every), "debian/rules lacks {every}");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut shown = 0;
        for image in listing.split("<image>").skip(1) {
            let url = image.split("</image>").next().expect("a closed image");
            let path = url
                .strip_prefix(theirs)
                .expect("a screenshot upstream keeps");
            // The inbox, light and dark, is Mailbox's own picture.
            let path = match path {
                "docs/screenshots/inbox.png" => "docs/screenshots/mailbox-light.png",
                "docs/screenshots/dark.png" => "docs/screenshots/mailbox-dark.png",
                other => other,
            };
            if path.ends_with("mailbox-light.png") || path.ends_with("mailbox-dark.png") {
                let swap = format!("{ours}{path}<|");
                assert!(rules.contains(&swap), "debian/rules lacks {swap}");
            }
            assert!(
                root.join(path).is_file(),
                "{path} is not in this repository"
            );
            shown += 1;
        }
        assert!(shown > 0, "the listing shows screenshots");
    }

    #[test]
    fn penguin_mail_keeps_its_links() {
        assert_eq!(
            PENGUIN_MAIL_LINKS.repository,
            "https://github.com/c9dev/penguin-mail"
        );
        assert_eq!(
            PENGUIN_MAIL_LINKS.own_project_help,
            "https://penguin-mail.com/help/gmail-own-project"
        );
        assert_eq!(PENGUIN_MAIL_LINKS.agent, "PenguinMail");
    }

    #[cfg(feature = "packaging-norvi")]
    #[test]
    fn the_norvi_lettering_is_one_outlined_wordmark() {
        let svg = NORVI_BRAND.wordmark;
        assert!(
            svg.starts_with("<svg class=\"wordmark\" viewBox=\""),
            "the sign-in page styles it by class and sizes it by viewBox: {svg}"
        );
        assert_eq!(svg.matches("<path d=\"M").count(), 1, "{svg}");
        assert!(!svg.contains("<text"), "no font needed: {svg}");
        assert!(!svg.contains("width="), "the page sizes it: {svg}");
    }

    /// Every ending a catalogue puts on the name, in the languages where
    /// the ending follows the name's sound, has a Mailbox form in
    /// name-forms.tsv. A sync that brings a new one fails here rather
    /// than showing "Mailbox'e" in Turkish.
    #[cfg(feature = "packaging-norvi")]
    #[test]
    fn every_inflected_mention_has_a_mailbox_form() {
        use mailrs_domain::brand::{UPSTREAM_NAME, forms};
        let known: Vec<&str> = forms(NORVI_BRAND.forms).map(|(from, _)| from).collect();
        for (po, attached) in [
            ("tr.po", &['\'', '’'][..]),
            (
                "ko_KR.po",
                &['이', '은', '을', '과', '가', '는', '를', '와'][..],
            ),
            ("de.po", &['s'][..]),
        ] {
            let path = format!("{}/../po/{po}", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).expect("the catalogue");
            for translated in msgstrs(&text) {
                let mut rest = translated.as_str();
                while let Some(at) = rest.find(UPSTREAM_NAME) {
                    let after = &rest[at + UPSTREAM_NAME.len()..];
                    if after.starts_with(attached) {
                        let ending: String = after
                            .char_indices()
                            .take_while(|&(i, c)| i == 0 || c.is_alphanumeric())
                            .map(|(_, c)| c)
                            .collect();
                        let form = format!("{UPSTREAM_NAME}{ending}");
                        assert!(
                            known.contains(&form.as_str()),
                            "{po}: {form:?} needs a line in name-forms.tsv: {translated}"
                        );
                    }
                    rest = after;
                }
            }
        }
    }

    /// Every catalogue keeps upstream's releases word for word, so each
    /// sentence that names them names Mailbox's instead.
    #[cfg(feature = "packaging-norvi")]
    #[test]
    fn every_sentence_naming_upstreams_releases_names_mailboxs() {
        use mailrs_domain::brand::{UPSTREAM_RELEASES, relinked};
        assert_eq!(
            format!("https://{}", NORVI_BRAND.releases),
            format!("{}/releases", MAILBOX_LINKS.repository)
        );
        assert_eq!(NORVI_BRAND.website, MAILBOX_LINKS.website);
        // One sentence offers Penguin Mail's Flatpak and snap, in a window
        // that only the AppImage is built with.
        let elsewhere = ["c9dev/penguin-mail#install", "snapcraft.io/penguin-mail"];
        let modules = include_str!("../../app/src/ui/mod.rs");
        let only_the_appimage = "#[cfg(feature = \"packaging-appimage\")]\npub mod sandbox_setup;";
        assert!(
            modules.contains(only_the_appimage),
            "this build shows it too"
        );
        let dir = format!("{}/../po", env!("CARGO_MANIFEST_DIR"));
        let mut named = 0;
        for entry in std::fs::read_dir(&dir).expect("the catalogues") {
            let path = entry.expect("a catalogue").path();
            if path.extension().is_none_or(|ext| ext != "po") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("the catalogue");
            for translated in msgstrs(&text) {
                // The header names upstream's issues for translators, and
                // no one reads it in the app.
                if translated.contains("Project-Id-Version:")
                    || !translated.contains("c9dev/penguin-mail")
                    || elsewhere.iter().all(|link| translated.contains(link))
                {
                    continue;
                }
                named += 1;
                let ours = relinked(translated.clone(), NORVI_BRAND.releases);
                assert!(
                    ours.contains(NORVI_BRAND.releases) && !ours.contains("c9dev"),
                    "{}: {translated:?} does not name {UPSTREAM_RELEASES} as it is",
                    path.display()
                );
            }
        }
        assert!(named > 0, "the catalogues name upstream's releases");
    }

    /// The translated strings of a catalogue, each msgstr's lines joined.
    #[cfg(feature = "packaging-norvi")]
    fn msgstrs(po: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut current: Option<String> = None;
        for line in po.lines() {
            let quoted = |l: &str| l.find('"').map(|i| l[i + 1..l.len() - 1].to_string());
            if line.starts_with("msgstr") {
                out.extend(current.take());
                current = quoted(line);
            } else if line.starts_with('"') {
                if let (Some(text), Some(more)) = (current.as_mut(), quoted(line)) {
                    text.push_str(&more);
                }
            } else {
                out.extend(current.take());
            }
        }
        out.extend(current);
        out
    }

    #[test]
    fn the_rpm_arch_and_store_packages_leave_updates_to_someone_else() {
        assert_eq!(Packaging::Rpm.updated_by(), Some(UpdatedBy::Dnf));
        assert_eq!(Packaging::Debian.updated_by(), Some(UpdatedBy::Deb));
        assert_eq!(Packaging::Arch.updated_by(), Some(UpdatedBy::Pacman));
        assert_eq!(Packaging::Flatpak.updated_by(), Some(UpdatedBy::Flatpak));
        assert_eq!(Packaging::Snap.updated_by(), Some(UpdatedBy::SnapStore));
        assert_eq!(Packaging::Native.updated_by(), None);
    }

    #[test]
    fn the_appimage_never_installs_a_native_update() {
        assert!(Packaging::AppImage.updated_by().is_some());
        assert!(Packaging::AppImage.runs_skills());
        assert_eq!(Packaging::Nix.updated_by(), Some(UpdatedBy::Nix));
        assert_eq!(Packaging::Native.updated_by(), None);
    }

    #[test]
    fn skills_run_only_outside_another_sandbox() {
        assert!(Packaging::Native.runs_skills());
        assert!(Packaging::Rpm.runs_skills());
        assert!(Packaging::Debian.runs_skills());
        assert!(Packaging::Arch.runs_skills());
        assert!(Packaging::Nix.runs_skills());
        assert!(!Packaging::Flatpak.runs_skills());
        assert!(!Packaging::Snap.runs_skills());
    }

    #[test]
    fn a_plain_build_is_native() {
        if !cfg!(any(
            feature = "packaging-rpm",
            feature = "packaging-debian",
            feature = "packaging-arch",
            feature = "packaging-flatpak",
            feature = "packaging-snap",
            feature = "packaging-nix",
            feature = "packaging-appimage",
            feature = "packaging-norvi"
        )) {
            assert_eq!(BUILT_FOR, Packaging::Native);
        }
    }

    #[test]
    fn the_norvi_package_leaves_updates_to_apt() {
        assert_eq!(Packaging::Norvi.updated_by(), Some(UpdatedBy::Apt));
        assert!(Packaging::Norvi.runs_skills());
        assert_eq!(UpdatedBy::Apt.line(), "Updates come from APT");
        if cfg!(feature = "packaging-norvi") {
            assert_eq!(BUILT_FOR, Packaging::Norvi);
        }
    }

    #[test]
    fn each_updater_names_itself() {
        assert_eq!(UpdatedBy::Dnf.line(), "Updates come from dnf");
        assert_eq!(UpdatedBy::Pacman.line(), "Updates come from pacman");
        assert_eq!(UpdatedBy::Flatpak.line(), "Updates come from Flatpak");
        assert_eq!(
            UpdatedBy::SnapStore.line(),
            "Updates come from the Snap Store"
        );
    }
}
