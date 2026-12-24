# Contributing

Mailbox is a mail and calendar app for Ubuntu, NorviTech's build of
[Penguin Mail](https://github.com/c9dev/penguin-mail). It takes pull requests:
fixes, translations, and features that fit what the app already does.

## Reporting a problem

Open an [issue](https://github.com/spencernorton/mailbox/issues/new/choose). A useful bug report says which version
you run (`mailbox --version`), what you did, what you expected and what
happened instead. `mailbox --demo` opens sample accounts that never touch a
real server; a problem that shows there is the easiest kind to fix. Security
problems go through [private vulnerability reporting](https://github.com/spencernorton/mailbox/security/advisories/new),
never a public issue.

## Sending a pull request

Pull requests are reviewed and squash-merged here, into `main`. Keep one change
to a pull request, say why it is needed, and sign off each commit
(`git commit -s`) to certify the [Developer Certificate of Origin](https://developercertificate.org/).
Never include secrets, account addresses, mail, host names or personal paths,
in code, tests or text: tests use `example.com` addresses and made-up names.

## How it is built

```
domain/   shared types, Gmail's label names, categories
tls/      the TLS checks every connection shares, and the certificates a
          person accepted
mime/     reading mail: charsets, address lists, HTML to text
gmail/    Gmail REST client, OAuth, quota limiter
graph/    Microsoft Graph client and OAuth
jmap/     JMAP client
ews/      Exchange Web Services client, with NTLM
discover/ from an address to its mail servers: the provider table, MX,
          autoconfig files, SRV records and a probe
dav/      CalDAV and CardDAV: WebDAV's XML, a client, and calendars and
          contacts read from iCalendar and vCard
sieve/    Sieve rules and the automatic reply, and a ManageSieve client
store/    SQLite schema and queries
sync/     one sync loop per account: bootstrap, history replay, backfill,
          mail actions, mailbox listing, and each account's Gmail settings
pgp/      OpenPGP mail through the person's own gpg
smime/    S/MIME mail through their gpgsm
ai/       model providers, tool calls, the Claude Code bridge
cli/      mailbox-cli, the command-line tool
client/   the app's logic without GTK: HTML cleaning, the conversation
          page, drafts, settings, plugins, the assistant and its tools
app/      the GTK 4 and libadwaita app, with the calendar view in
          app/src/ui/calendar/
testmail/ Dovecot, Mailpit and Radicale in Docker, for the tests that want
          a real server
```

The terms the code uses are defined in [CONTEXT.md](CONTEXT.md).

## Building from source

On Ubuntu 26.04:

```sh
scripts/ci-deps.sh                   # the build dependencies and the Rust toolchain
cargo run -p mailrs --features packaging-norvi -- --demo
```

`--features packaging-norvi` builds Mailbox itself (the app ID
`com.norvitech.Mailbox`, its artwork, and updates left to APT); without it the
build is plain Penguin Mail. The Debian package builds with
`dpkg-buildpackage -us -uc -b -d`, which runs `debian/rules`.

## Checks

```sh
cargo test --workspace                                                # no network
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p mailrs -p mailrs-client --all-targets --features mailrs/packaging-norvi -- -D warnings
cargo clippy -p mailrs-cli --all-targets --features packaging-norvi -- -D warnings
scripts/update-po.sh --check                                          # translation template current
scripts/metainfo.sh --check                                           # release list matches CHANGELOG.md
scripts/a11y-names.sh                                                 # every control has a name
```

CI runs these on every pull request in an Ubuntu 26.04 container set up by
`scripts/ci-deps.sh`, then builds the Debian package, checks it with Lintian,
installs it and starts it on a hidden display. The OpenPGP and S/MIME tests
build a throwaway GnuPG keyring; `PENGUIN_MAIL_REQUIRE_CRYPTO=1`, which CI
sets, makes a missing `gpg` or `gpgsm` a failure instead of a skip. The checks
that draw the interface skip in the same way without a display. CI runs them on
a hidden one with `PENGUIN_MAIL_REQUIRE_DISPLAY=1`.

## Releasing

A release is a `vX.Y.Z` tag on `main` whose version matches `Cargo.toml`,
`debian/changelog` and a `## X.Y.Z — YYYY-MM-DD` heading in `CHANGELOG.md`.
The release workflow builds the package, and publishes it with the exact
source and their checksums; NorviTech's APT repository imports it from there.

## Licence

By contributing you agree that your work is licensed under the
[GPL-3.0-or-later](LICENSE), as the rest of Mailbox is.
