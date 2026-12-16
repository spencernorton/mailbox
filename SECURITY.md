# Security policy

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub:
**[Report a vulnerability](https://github.com/spencernorton/mailbox/security/advisories/new)**.
Do not open a public issue, and do not include real passwords, tokens, mail,
account addresses or personal paths in the report: a description and a minimal
reproduction are enough.

There is no e-mail address for security reports; the advisory form is the
only channel, and it is the one that is monitored. You will get an
acknowledgement within a week. Fixes ship as a tagged release; the advisory
is published once the release is out, and credits you unless you ask
otherwise.

## Supported versions

Only the latest tagged release is supported. Mailbox has no LTS line.

## Scope

In scope: this repository's code and the packages it ships.
Out of scope: the mail and calendar servers Mailbox connects to, and the
upstream Penguin Mail project's own releases.

## What Mailbox does with credentials and data

- **Passwords and sign-in tokens** live in your desktop's keyring (the Secret
  Service), never in a file Mailbox writes.
- **Mail, calendars and contacts** are kept in a local store under
  `~/.local/share/penguin-mail/`, readable only by your user (`0700`).
- **Mailbox talks to your own mail and calendar servers**, and to the sign-in
  services of Microsoft and Google when you add such an account. No NorviTech
  server sits in the middle, and nothing is sent anywhere for telemetry.
- **The sign-in client IDs** compiled into the package identify the app to
  Microsoft and Google; they are public by design and grant nothing on their own.
