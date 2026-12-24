<p align="center">
  <img src="app/data/norvi/icons/256x256/apps/com.norvitech.Mailbox.png" alt="Mailbox icon" width="96">
</p>

<h1 align="center">Mailbox</h1>

<p align="center">
  <strong>A native mail and calendar app for the Linux desktop that finds the best time for every meeting.</strong><br>
  Built in Rust with GTK4 and Libadwaita for Ubuntu 26.04, GNOME and Wayland.
</p>

<p align="center">
  <a href="https://norvitech.com"><img alt="NorviTech Suite" src="https://img.shields.io/badge/NorviTech-Suite-FD8024.svg"></a>
  <a href="https://github.com/spencernorton/mailbox/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/spencernorton/mailbox/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/spencernorton/mailbox/tags"><img alt="Latest release" src="https://img.shields.io/github/v/tag/spencernorton/mailbox?label=release&sort=semver"></a>
  <a href="https://norvitech.com/#install"><img alt="APT for Ubuntu 26.04" src="https://img.shields.io/badge/apt-Ubuntu%2026.04-e95420.svg"></a>
  <a href="LICENSE"><img alt="Licence" src="https://img.shields.io/badge/licence-GPL--3.0--or--later-blue.svg"></a>
  <a href="https://buy.stripe.com/8x26oH2U44f65TRe574wM04"><img alt="Donate" src="https://img.shields.io/badge/donate-Stripe-635bff.svg?logo=stripe&logoColor=white"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/mailbox-dark.png">
    <img alt="Mailbox showing an inbox with sender pictures beside the folder sidebar, and an open conversation." src="docs/screenshots/mailbox-light.png" width="900">
  </picture>
</p>

*Demonstration accounts in an isolated sandbox, with made-up people and mail — nothing personal.*

**Mailbox** is a mail and calendar app for Ubuntu 26.04, GNOME and Wayland. It keeps Microsoft 365, Outlook.com, Gmail, Exchange servers and any IMAP, POP3 or JMAP account in one window with their calendars and contacts, and keeps them in sync from the system tray. It is NorviTech's build of [Penguin Mail](https://github.com/c9dev/penguin-mail), with its own scheduling, search and look.

## What it does

**Every account in one place.** Microsoft 365 and Outlook.com sign in through Microsoft's own page, Gmail through a free Google project of your own that Mailbox walks you through, and IMAP, POP3 and JMAP accounts sit beside them with their calendars and contacts. An Exchange server a company runs itself works for mail. Sync runs from the tray, so new mail arrives while the window is closed.

**Meetings that fit everyone.** An event opens in a window of its own that draws the day for you and each guest from their free/busy. Best times recommends the five best times in the next two weeks, inside everyone's working hours and time zones, and says why each one ranks where it does; Use moves the meeting there.

**Search that finds things.** Results are ranked by relevance and by what the mail means. Plural and past-tense forms find each other, names such as T-Mobile stay whole, and a typo still finds the word your mail holds.

**What you write is kept.** Drafts save themselves, a message is stored the moment you press Send, and Mailbox asks before it closes on something unsent.

**Contacts and tasks beside your mail.** One row per person across your accounts, and tasks you make from a message that tick themselves when you reply.

**Packages that track themselves.** Mailbox finds tracking numbers and Amazon deliveries in your mail, follows each package on a page of its own, and tells you when it is delivered. It reads the mail on your computer and asks no carrier.

**Plugins and smart folders.** Sandboxed plugins add folders, actions and meeting links, and a smart folder lists one folder from every account, such as every inbox at once.

**Private by default.** Mail and calendars stay in a store on your machine, and passwords and sign-in tokens stay in the desktop keyring. OpenPGP and S/MIME sign and encrypt with your own gpg and gpgsm.

## Install

### Ubuntu 26.04 — APT repository

```sh
curl -fsSL https://apt.norvitech.com/setup.sh | sudo sh
sudo apt install mailbox
```

*You can also download the `.deb` package and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/spencernorton/mailbox/releases). Mailbox replaces an installed `penguin-mail` package and keeps its accounts and mail.*

### From source (Ubuntu 26.04)

```sh
scripts/ci-deps.sh
cargo run --release -p mailrs --features packaging-norvi
```

Mailbox is published as a Debian package for Ubuntu 26.04 only; there is no Flatpak, Snap or macOS build of it.

## Documentation

- [CHANGELOG.md](CHANGELOG.md) — what changed in each release.
- [docs/setup.md](docs/setup.md) — adding accounts, Microsoft 365 accounts whose organization must approve Mailbox, and the config file.
- [docs/gmail-own-project.md](docs/gmail-own-project.md) — Gmail with your own Google project, step by step.
- [docs/privacy-policy.md](docs/privacy-policy.md) — what Mailbox accesses, where it goes, and how it is protected.
- [docs/search.md](docs/search.md) — how search ranks results and what it reads.
- [docs/plugins.md](docs/plugins.md) — writing and running plugins.
- [docs/message-actions.md](docs/message-actions.md) — handing a message to a program of your own.
- [docs/assistant.md](docs/assistant.md) — the built-in assistant.
- [docs/accessibility.md](docs/accessibility.md) — keyboard and screen-reader support.
- [CONTRIBUTING.md](CONTRIBUTING.md) — building, the checks, and how changes land.

## Where your data lives

| Path | Purpose |
|---|---|
| `~/.local/share/penguin-mail/` | The local store of mail, calendars and contacts (`mailrs.db`), private to your user (`0700`) |
| `~/.config/penguin-mail/` | Settings (`settings.toml`, `config.toml`) and plugins |
| `~/.local/share/penguin-mail/models/` | The search model, downloaded once while Search by Meaning is on |
| `~/.cache/penguin-mail/` | Contact photos, sender pictures and other caches |
| The desktop keyring (Secret Service) | Passwords and sign-in tokens |

Mailbox connects only to your own mail and calendar servers, to Microsoft's and Google's sign-in pages for those accounts, to a sender's own website or a public icon service for sender pictures, to Hugging Face once for the search model, and to an AI provider only if you set one up for the assistant; nothing goes to NorviTech. The [privacy policy](docs/privacy-policy.md) has the details.

## Contributing and support

- Bugs and feature requests: [open an issue](https://github.com/spencernorton/mailbox/issues/new/choose). Questions: [Discussions](https://github.com/spencernorton/mailbox/discussions).
- Security reports: [private vulnerability reporting](https://github.com/spencernorton/mailbox/security/advisories/new) — see [SECURITY.md](SECURITY.md). There is no e-mail address; that is deliberate.
- Pull requests are welcome; read [CONTRIBUTING.md](CONTRIBUTING.md) first (pull requests are reviewed and squash-merged here).
- If Mailbox saves you time, you can [support its development](https://buy.stripe.com/8x26oH2U44f65TRe574wM04).

## Development

```sh
cargo test --workspace                                                # no network needed
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p mailrs -p mailrs-client --all-targets --features mailrs/packaging-norvi -- -D warnings
cargo clippy -p mailrs-cli --all-targets --features packaging-norvi -- -D warnings
scripts/update-po.sh --check && scripts/metainfo.sh --check
dpkg-buildpackage -us -uc -b -d && lintian --fail-on error,warning ../mailbox_*.deb
```

## Licence

[GPL-3.0-or-later](LICENSE) © Spencer Norton

Mailbox is a fork of [Penguin Mail](https://github.com/c9dev/penguin-mail) (at its release 1.1.3), inheriting its GPL-3.0-or-later licence. Upstream attribution and third-party notices live in [NOTICE](NOTICE).

---

<p align="center">
  <a href="https://norvitech.com"><img alt="Part of the NorviTech Suite — open-source apps for the Linux desktop and the self-hosted stack" src="https://norvitech.com/assets/banner.svg" width="640"></a>
</p>

<p align="center">
  <a href="https://github.com/spencernorton/helios">Helios</a> ·
  <a href="https://github.com/spencernorton/apsis-messenger">Apsis Messenger</a> ·
  <a href="https://github.com/spencernorton/mailbox">Mailbox</a> ·
  <a href="https://github.com/spencernorton/DH-Waypoint">DH-Waypoint</a> ·
  <a href="https://github.com/spencernorton/armiger">Armiger</a> ·
  <a href="https://github.com/spencernorton/arrmes">Arrmes</a> ·
  <a href="https://github.com/spencernorton/endexis">Endexis</a> ·
  <a href="https://github.com/spencernorton/xnote">XNote</a> ·
  <a href="https://github.com/spencernorton/xnote-placement">XNote Placement</a> ·
  <a href="https://github.com/spencernorton/snipsnap">SnipSnap</a> ·
  <a href="https://github.com/spencernorton/conductor">Conductor</a> ·
  <a href="https://github.com/spencernorton/norvi-os">NorviOS</a> ·
  <a href="https://github.com/spencernorton/indigo">Indigo</a> ·
  <a href="https://github.com/spencernorton/roadtrack">Road Track</a> ·
  <a href="https://github.com/spencernorton/nighthawk-omada-shim">Nighthawk Omada Shim</a> ·
  <a href="https://github.com/spencernorton/netgear-rs700s-firmware">Netgear RS700S Firmware</a> ·
  <a href="https://norvitech.com">norvitech.com</a>
</p>
