# Working on Mailbox

Mailbox is NorviTech's build of Penguin Mail: a Rust GTK4 and Libadwaita
mail and calendar app for Ubuntu 26.04. This file is the short version of
how changes are made here; `CONTRIBUTING.md` has the detail.

## Shape of the code

- A Cargo workspace. `app/` is the GTK app, `client/` is its logic without
  GTK, `sync/` keeps each account in step, `store/` is the SQLite store, and
  the protocol crates (`gmail/`, `graph/`, `ews/`, `imap/`, `jmap/`, `pop3/`,
  `dav/`, `sieve/`) talk to servers. `CONTEXT.md` defines the terms the code
  uses.
- The `packaging-norvi` feature builds Mailbox itself: the app ID
  `com.norvitech.Mailbox`, its artwork and name, and updates left to APT.
  Without it the build is plain Penguin Mail. `debian/rules` builds with it.
- `app/src/old_id.rs` carries people's desktop choices over from the IDs
  the app had before. Data folders keep upstream's `penguin-mail` name.

## Making a change

- One change to a pull request, on a branch named for it (`fix/…`,
  `docs/…`, `feat/…`), signed off (`git commit -s`), squash-merged.
- Every string a person reads goes through `mailrs_domain::translate`
  (`gettext`, `fill`). A new file with strings joins `po/POTFILES.in`, and
  `scripts/update-po.sh` refreshes the catalogue; keep `po/pt_PT.po`
  complete (European Portuguese). `en_GB` is generated.
- Tests use made-up people at `example.com`-style addresses and never a
  real person's address, host name or path.
- Say what changed for people in `CHANGELOG.md`, under the next version's
  heading.

## Checks

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p mailrs -p mailrs-client --all-targets --features mailrs/packaging-norvi -- -D warnings
cargo clippy -p mailrs-cli --all-targets --features packaging-norvi -- -D warnings
scripts/update-po.sh --check
scripts/metainfo.sh --check
scripts/a11y-names.sh
```

CI runs these, builds the Debian package, checks it with Lintian, installs
it and starts it on a hidden display.

## Releasing

A release is a `vX.Y.Z` tag on `main` whose version matches `Cargo.toml`,
`debian/changelog` and a `## X.Y.Z — YYYY-MM-DD` heading in `CHANGELOG.md`
(`scripts/metainfo.sh` then lists it in the AppStream metadata). The
release workflow publishes the package CI built, the exact source and
their checksums, and NorviTech's APT repository imports it from there.

## Upstream

Upstream is `c9dev/penguin-mail`. Its changes come in by merging one of its
releases into a branch here, keeping upstream's behaviour and laying
Mailbox's changes back over it, then a pull request like any other.

Last merged: 1.1.3, commit `19b92f43566c894268008ea812634e1cc1281dc5`.

- Pull requests are squashed, so Git does not know what was merged and would
  bring every settled conflict back. Tell it first, in your clone:

  ```sh
  merged=$(git log --format=%H -1 --grep '^Merge Penguin Mail 1.1.3')
  git replace --graft "$merged" "$merged^" 19b92f43566c894268008ea812634e1cc1281dc5
  ```

- The store's steps are numbered by their place in `MIGRATIONS`
  (`store/src/schema.rs`). Upstream's 70 to 87 are 74 to 91 here. Append its
  next ones after the last and give each a line in `LEAVES`: a store may have
  had them under upstream's numbers.
- Read what upstream sends off the computer by default. Mailbox's privacy
  policy promises more than upstream's, so such a default may have to change
  here, as `read_bookings_with_assistant` did.
