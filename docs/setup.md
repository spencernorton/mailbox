# Setting up Mailbox

Mailbox works with Microsoft 365 and Outlook.com accounts, with Gmail, with
an Exchange server a company runs itself, and with any mail provider that
offers IMAP, POP3 and SMTP or JMAP, such as Fastmail, iCloud or Yahoo. Add
each account in the app; a Gmail account can also be added from the command
line.

## Adding an account

The first window shows the providers you can add. For each account after the
first, open the main menu and choose **Add Account**. From a terminal,
`mailbox-cli account add` does the same for a Gmail account.

### Microsoft 365 and Outlook.com

Choose **Microsoft**. Mailbox opens Microsoft's own sign-in page in your web
browser: sign in, allow the permissions Mailbox asks for, then come back to
the app. This works for personal accounts (Outlook.com, Hotmail, Live) and
for Microsoft 365 work or school accounts. Mailbox never sees your password;
Microsoft gives it a sign-in token, which stays in your desktop's keyring.
The [privacy policy](privacy-policy.md#what-mailbox-accesses-in-a-microsoft-account)
says what each permission is for.

### Microsoft 365 at work or school

Many organizations let only apps an administrator approved sign in. Microsoft
then shows **Need admin approval**, and Mailbox says "Your organization's
administrator must approve Mailbox." Ask your IT department to approve
Mailbox; once they have, add the account again. Microsoft may instead offer
to send your administrator a request for approval, which they answer in the
Microsoft Entra admin center.

**For administrators.** Mailbox is a public client (a desktop app with no
secret) that signs in with PKCE through the system browser and the loopback
redirect `http://localhost`.

| | |
|---|---|
| Application (client) ID | `c321f746-3b83-4493-947b-9019ce9193cf` |
| Name on Microsoft's pages | Mailbox (Microsoft may show its publisher as unverified) |
| Delegated Microsoft Graph permissions | `User.Read`, `Mail.ReadWrite`, `Mail.Send`, `MailboxSettings.ReadWrite`, `Calendars.ReadWrite`, `Contacts.ReadWrite`, and `openid` and `offline_access` |
| Only when a shared mailbox is added | `Mail.ReadWrite.Shared`, `Mail.Send.Shared` |
| Application permissions | None. Mailbox reaches only the mailboxes its user can reach. |

To approve Mailbox for everyone in your organization, use an account that may
grant tenant-wide consent for delegated permissions, such as a Cloud
Application Administrator, and either:

- add your own account in Mailbox, and on Microsoft's permission screen tick
  **Consent on behalf of your organization** before **Accept**. You can remove
  the account from Mailbox afterwards; the approval stays. Or
- open Microsoft's admin consent page for Mailbox, which asks for the same
  permissions, shared mailboxes included:

  ```text
  https://login.microsoftonline.com/organizations/v2.0/adminconsent?client_id=c321f746-3b83-4493-947b-9019ce9193cf&redirect_uri=http%3A%2F%2Flocalhost&scope=https%3A%2F%2Fgraph.microsoft.com%2FUser.Read%20https%3A%2F%2Fgraph.microsoft.com%2FMail.ReadWrite%20https%3A%2F%2Fgraph.microsoft.com%2FMail.Send%20https%3A%2F%2Fgraph.microsoft.com%2FMailboxSettings.ReadWrite%20https%3A%2F%2Fgraph.microsoft.com%2FCalendars.ReadWrite%20https%3A%2F%2Fgraph.microsoft.com%2FContacts.ReadWrite%20https%3A%2F%2Fgraph.microsoft.com%2FMail.ReadWrite.Shared%20https%3A%2F%2Fgraph.microsoft.com%2FMail.Send.Shared
  ```

  After you accept, Microsoft sends the browser to `http://localhost`, which
  does not load; the approval is already done.

The approved app then appears under **Enterprise applications** in the
Microsoft Entra admin center, where you can review its permissions, limit it
to assigned users, or revoke it. Your Conditional Access policies apply to
it as to any other app.

### Gmail

Choose **Google**, then pick how Mailbox signs in to Gmail:

- **Set up your own Google project** (Recommended) gives Mailbox every
  Gmail feature: mail, labels, filters and your automatic reply, the
  calendar, contacts, and files you attach to events in Drive. It's free,
  takes about 10 minutes, and you do it once; Mailbox walks you through it.
  See [Gmail with your own Google project](gmail-own-project.md). A Google
  Workspace account whose administrator allows only approved apps may still
  sign in this way with an **Internal** project, where the organization lets
  its people make one.
- **Use the Google account on this computer** uses a Google account you
  added in Ubuntu's Settings → Online Accounts (**Add your Google account to
  this computer** when there is none yet), and reads and sends its mail over
  IMAP and SMTP.
- **Use a password from Google** signs in over IMAP and SMTP with an app
  password you make in your Google account, which needs 2-Step
  Verification.

The last two are quick and bring the mail only. Mailbox has no Google
sign-in of its own, so their calendar and contacts come through your own
Google project: choose **Continue to Google** when Mailbox offers them after
you add the account, or **Connect** beside the calendar later. Mailbox opens
the same setup, or goes straight to the project you set up before, and asks
it only for the calendar, contacts and Drive files, since the mail already
comes another way.

Through your own project, adding a Google account asks for every permission
Mailbox uses in that one visit, so you never see a second consent screen for
automatic replies and Rules, contacts, the calendar and its list of
calendars, Google Drive files, or Delete Forever. Leave a box unticked and
the feature it serves turns off with a reason rather than an error, and
offers **Grant Access** where you would use it: in the calendar sidebar, on
an invitation, in Preferences, or when you first try the feature. Mail keeps
syncing throughout.

Accounts you added through an older setup page signed in with a Google Cloud
client of your own, kept in `~/.config/penguin-mail/config.toml`. They keep
working, and signing one in again keeps its client.

### Other providers

Choose your provider, or **Other**, and type your address. Mailbox finds the
server settings for you and says what the provider needs, such as an app
password for iCloud, Fastmail or Yahoo, with a link to the page where you
make one. If it can't find them, **Enter Server Settings** lets you type the
incoming (IMAP) and outgoing (SMTP) servers yourself. The password goes to
your desktop's keyring, never into a file.

The account appears in the sidebar and starts downloading.

### Exchange Server

For mail on an Exchange server your company runs itself, choose **Exchange
Server**. Give your address, the server's web address (the form suggests one
from your address), your user name with its Windows domain, such as
`COMPANY\ann`, and your password. Mailbox signs in the way Outlook does and
sends your password only over an encrypted connection. Microsoft 365 is not
this: choose **Microsoft** for it.

These accounts have folders, mail, search, drafts and sending. They have no
calendar, contacts or rules on the server, and Mailbox checks them for new
mail instead of being told of it. They have been tried only against a test
server, so [tell us](https://github.com/spencernorton/mailbox/issues) what you
find.

### Account order and defaults

In **Preferences > Accounts**, drag an account's handle above or below another
account. **Move Up** and **Move Down** do the same from the keyboard. This order
applies to the sidebar and account menus throughout Mailbox.

Choose **Default Account** above the account list. Turn on **Use Default Account
for All Tasks** to use it for new messages, replies, forwards, calendar events,
assistant actions and startup. Otherwise, expand **Defaults by Task** to choose
each separately. Turning the switch off restores your individual choices.

The automatic choices keep the account on screen for new messages, the original
account for replies and forwards, the last calendar account used for events, and
All Inboxes at startup. Assistant actions follow the new-message choice unless
you choose another account. An account you explicitly choose in a composer or
assistant request takes precedence. Saved drafts and existing events keep their
accounts. If a chosen account is unavailable, the task falls back to its
automatic choice; calendar events also require a writable calendar.

### Sender addresses and suffixes

Under **Preferences > Accounts**, expand your IMAP or POP3 account and
open **Addresses You Send From**. Add the addresses you send from through
that account there. Each uses that account's existing
SMTP server and credentials. Choose a default address for new messages and
an optional sender name. Google accounts keep using the addresses verified
in Gmail.

Enable **Allow +suffix** or **Allow .suffix** for each address whose server
accepts them. In the composer's **From** row, choose an address and enter a
suffix including its separator, such as `+shop` or `.orders`. The full
address appears below it. A suffix inherits its base address's name and
signature and stays with the saved draft.

Replies select the matching address in the original message's To or Cc,
including permitted suffixes on the same domain. Reply All leaves those
addresses out of the recipients. If no address matches, the account's
default is used. Delivery headers such as Delivered-To are not used, so
mail received through a blind copy or forwarding may need a manual From
choice. A reply to your own sent message can keep its original From.

### Shared Microsoft 365 mailboxes

In **Preferences → Accounts**, expand the Microsoft 365 account that has
access and choose **Add Shared Mailbox**. Enter the shared mailbox's address
and sign in as the account shown to grant shared-mail access. Mailbox
checks access before adding the mailbox as a separate account in the sidebar.
No password or separate sign-in is needed for the shared address.

Your administrator must grant **Full Access** to read and manage its mail.
Sending also requires **Send As** or **Send on Behalf** permission. Microsoft
checks those permissions when sending. Mail sent through the shared mailbox
is saved in its Sent Items by default, subject to your organization's policy.

Shared mailboxes offer mail, folders, drafts and attachments. Their calendars,
contacts, categories, rules and automatic replies are not included. Add each
mailbox by address; automatic discovery and on-premises Exchange are not
supported. Remove shared mailboxes before removing their sign-in account.

Messages sent or saved as drafts in a shared mailbox must be at most 3 MB,
including the encoded attachments. Make files smaller or send them apart to
stay within this limit. Microsoft does not support large attachment uploads
through delegated shared-mail access.

### Proton Mail Bridge

Proton Mail needs Bridge for IMAP and SMTP. Set up its certificate before
signing in to Mailbox:

1. Start Bridge. Under **Settings > Advanced settings > Export TLS
   certificates**, export the certificate to a folder only you can access.
   Bridge also exports a private key. Keep that key out of Mailbox's
   certificate file and remove the exported copy when you no longer need it.
2. Copy **only the public certificate** to
   `~/.config/penguin-mail/proton-bridge-cert.pem`, creating the folder
   first if it does not exist. The file must contain one PEM
   `BEGIN CERTIFICATE` block and no private key. You can copy the exported
   certificate even if Bridge gave it a different file extension.
3. In Bridge, copy the account's IMAP and SMTP settings and its Bridge
   password. Choose **Enter Server Settings** in Mailbox. Use `127.0.0.1`
   for both hosts and enter the ports and security types shown by Bridge.
   Use the Bridge password, not your Proton account password.

Mailbox accepts that exact certificate for connections to `127.0.0.1`.
If Bridge replaces its certificate, export and copy the new public certificate
before signing in again. Mailbox reads the file on each connection, so
you do not need to restart it. A different certificate on `127.0.0.1`, and
all certificates on other hosts, still go through the system's certificate
checks, and the review described under
[A server with its own certificate](#a-server-with-its-own-certificate).
[Proton's Bridge settings guide](https://proton.me/support/comprehensive-guide-to-bridge-settings)
describes the export option.

### A server with its own certificate

A company server, or one you run yourself, often shows a certificate your
computer does not trust: one signed by the company's own authority, one the
server signed itself, or one made for another name. Mailbox checks it
against your system's trusted authorities first. When that fails it stops and
shows you the facts: the server and port, why your computer refused the
certificate, the names it covers, who issued it, the dates it is valid, and its
SHA-256 fingerprint in groups of four digits. Check the fingerprint with
whoever runs the server, then choose **Accept This Certificate**, or Cancel.

- While you add an account, the review opens when the connection test fails on
  a certificate. After you accept, the test runs again. A server's incoming and
  outgoing hosts can each show their own certificate, so you may see it twice.
- On an account that is already set up, the sidebar marks the account and a
  banner offers **Review Certificate** when a server's certificate is new or has
  changed.

What you accept is that exact certificate, for that host and port, for that
account. It is not the issuer and not the server in general. If the server
shows any other certificate later, Mailbox asks again and shows the old
and the new fingerprint. The handshake's signature checks still run on a
certificate you accepted. Removing the account removes what you accepted. A
certificate your system does trust passes without a question, and sign-in and
API hosts of Google and Microsoft never offer the choice.

It applies to the mail, outgoing mail, POP3, ManageSieve, CalDAV and CardDAV
servers of your own accounts. Adding your company's authority to the system's
trusted authorities still works too, and then no review appears.

### Calendars, contacts and rules on other providers

Mailbox looks for an IMAP account's calendar (CalDAV), contacts (CardDAV)
and rules server (ManageSieve) when you add the account, with the same
password. Fastmail, iCloud, Yahoo, Zoho, GMX, WEB.DE, mail.com, Yandex,
mailbox.org and Posteo are known; for another server it asks the domain's
DNS and its well-known addresses. **Preferences > Accounts** lists what it
found inside each account under **Calendar, Contacts and Rules Servers**,
with **Find Again**, and **Edit** to type a CalDAV or CardDAV address
yourself. A server outside your address's domain waits there for you to
press **Use It** before your password goes to it. Where the server runs no
rules, Mailbox runs them on this computer while it is open.

### A calendar without mail

A calendar that belongs to none of your mail accounts, such as one on a
Nextcloud or Radicale server, is added on its own. Choose **Add Account**,
then **Add a calendar without mail** under the tiles, and type the
server's address, your user name and your password. The address must be
HTTPS. Where the server uses two-step sign-in, make an app password for
Mailbox there and type that one.

The server's calendars appear in the calendar under your user name and
the server's host, beside your other accounts' calendars. The account has
no mail, so it is listed nowhere in the mail window. The button beside its
heading in the calendar's sidebar signs it in again or removes it. An
invitation you answer there reaches its organizer when the server sends
replies itself, as Nextcloud does; on a server that does not, the answer is
saved on your calendar and Mailbox says nobody was told. Until the server
has said which it does, as it does when the calendar first reads, Mailbox
says nobody will be told. Propose New Time goes out as mail, so it is not
offered on these invitations.

### A calendar from a link

To follow a calendar someone publishes, such as a holiday calendar, choose
**Add Calendar** in the calendar's sidebar, then **Subscribe to Calendar
Link**, and paste its `https` or `webcal` address. It needs no sign-in and no
account, shows under Subscriptions, can only be read, and updates itself
every few hours.

## The config file

Mailbox needs no config file. To change how often it checks for mail, how
many days of mail it keeps, or how much message text it caches, write
`~/.config/penguin-mail/config.toml`:

```toml
# These are the defaults.
[sync]
poll_seconds = 30
window_days = 30
body_cache_mb = 1024
body_prefetch_count = 0
```

**Preferences → Sync → Storage → Download Recent Inbox Messages** can keep
text for the newest 100, 300, or 1,000 Inbox messages per account before you
open them. Off is the default. A custom `body_prefetch_count` in the config
file uses the same setting. The existing message cache limit still applies,
so this is a cache rather than a permanent offline archive. Downloads run
after sync and backfill, yield to foreground actions, and preserve unread
state. Attached files and remote images stay on the server. POP3 ignores
this setting because it already downloads whole messages.

Temporary failures retry with the sync engine's backoff. Attempt tracking
stays within the selected newest messages, so it does not grow with the
account's lifetime or repeatedly download bodies the cache cannot hold.

Opening a custom or nested IMAP folder, Sent, or Drafts lists its server mail
beyond this background window. Each page reads at most 25 messages' metadata
per IMAP account, without
message text or attachments, and leaves unread mail unread. Scroll down or
choose **More** below the list for another page. More also works when a page
contains only replies to one conversation and has no scrollbar. A failed
page leaves the rows already loaded and can be tried again with More.
Refresh starts a fresh server listing after mail moves or is deleted.

Pages walk the server's UIDs from newest to oldest. The loaded rows are
sorted by date and grouped with the same local threading as synced mail;
imported mail can therefore change the order as more pages arrive. Listing
keeps metadata in the mail cache for threading and offline use, not message
bodies. This metadata still follows normal sync-window pruning and is not
protected by opening the folder. Offline, only cached mail is available;
a failed server listing says so rather than claiming the folder is empty.
The body cache limit still applies to message text, not listing metadata.
Gmail labels, JMAP, Outlook and local POP3 folders keep their existing
listing behavior. Unified Sent and Drafts combine these accounts' cached
mail with the IMAP server pages.

A failed first folder load can be retried by reopening the folder or choosing
**Check for Mail**. Pending loads coalesce until the headers reach the store;
a later visit can retry a load that failed or was canceled. The first visit
after a restart also repairs headers an older client may have skipped.

Mailbox keeps your refresh tokens in the desktop keyring, not in this file.

## A Google client in the environment

Instead of giving Mailbox your project's key file in the setup, you can name
a Google client of your own in Mailbox's environment. Make the project and
its key as [Gmail with your own Google project](gmail-own-project.md) says,
and copy the client ID and client secret from Google Cloud's Clients page.

Set `PENGUIN_MAIL_GOOGLE_CLIENT_ID` and `PENGUIN_MAIL_GOOGLE_CLIENT_SECRET`,
then choose **Add Account** and **Google**. The sign-in page says "Signing in
with your own Google client". If only one of the two is set, Mailbox says
which one is missing and opens no page.

```sh
PENGUIN_MAIL_GOOGLE_CLIENT_ID=1234567890-abc.apps.googleusercontent.com \
PENGUIN_MAIL_GOOGLE_CLIENT_SECRET=GOCSPX-... \
mailbox
```

Quit Mailbox first: a second start hands over to the copy already running,
which does not see the new variables. `mailbox-cli account add` reads the
same two variables.

An account added this way keeps its client in the keyring beside its
refresh token, under the service `penguin-mail-google-client`, and
refreshes through that client at every start, with or without the
variables. You need them again only to add another account. Signing an
account in again keeps its client. Removing the account deletes its client
from the keyring.

Your shell's history and a script that sets the variables keep the client
secret in plain text. Google issues a desktop client secret to identify the
app rather than to protect it, so this exposes no mail, but clear it once
the account is added.

## Building your own copy

`debian/rules` builds the package from this tree: `dpkg-buildpackage -us -uc
-b -d` after `scripts/ci-deps.sh`. It carries Mailbox's Microsoft client ID
in the open, since a public client's ID names the app and is no secret. A
copy run straight from the source tree takes the same ID from
`graph/microsoft-client-id`:

```sh
cargo run --release -p mailrs --features packaging-norvi
```

The CI and release workflows take no secrets.

A build signs in to Google or Microsoft with a client of the build's own only
when it was compiled with these variables:

- `PENGUIN_MAIL_GOOGLE_CLIENT_ID`
- `PENGUIN_MAIL_GOOGLE_CLIENT_SECRET`
- `PENGUIN_MAIL_MICROSOFT_CLIENT_ID`

Mailbox is built without a Google client, so Gmail goes through each
person's own project as [Gmail](#gmail) says. A copy built with a Google
client asks it for the calendar, contacts and Drive files of accounts that
read their mail through Online Accounts or an app password. Google issues a
desktop client secret to identify the app, and anyone who downloads a
desktop app can read it; your refresh tokens are what grant access to mail.

To build with a Microsoft client of your own, register a public client in
Microsoft Entra for "Accounts in any organizational directory and personal
Microsoft accounts", with the platform "Mobile and desktop applications" and
the redirect `http://localhost`, and set `PENGUIN_MAIL_MICROSOFT_CLIENT_ID` to
its ID when you build.

## The command line

The package installs `mailbox-cli`, which adds and syncs Gmail accounts and
reads the local store. From the source tree, `cargo run --release -p
mailrs-cli --` runs the same commands.

```sh
mailbox-cli account add                                # sign a Gmail account in
mailbox-cli account list
mailbox-cli sync                                       # Ctrl-C to stop
mailbox-cli threads                                    # unified inbox
mailbox-cli threads --account you@gmail.com --label SENT
mailbox-cli show you@gmail.com <thread-id>
mailbox-cli triage you@gmail.com <thread-id> archive
mailbox-cli account remove you@gmail.com
```

## Updates

Mailbox does not update itself. APT brings new versions from NorviTech's
repository with the rest of Ubuntu's updates (`sudo apt upgrade`), and the
About window says so. The `.deb` and its `SHA256SUMS.txt` are also on the
[releases page](https://github.com/spencernorton/mailbox/releases).

## Where things live

| What | Where | Override |
|---|---|---|
| Config | `~/.config/penguin-mail/config.toml` | `MAILRS_CONFIG` |
| Mail cache | `~/.local/share/penguin-mail/mailrs.db` | `MAILRS_DATA_DIR` |
| Search model | `~/.local/share/penguin-mail/models` | |
| Contact photos, sender pictures and other caches | `~/.cache/penguin-mail/` | |
| Refresh tokens | GNOME keyring, service `mailrs`, one entry per address | |
| IMAP passwords | GNOME keyring, service `penguin-mail-imap` | |
| Google project keys | GNOME keyring, service `penguin-mail-google-client` | |

The folders and keyring services keep Penguin Mail's names, so a copy that
replaced `penguin-mail` keeps its accounts and stays signed in.

`mailbox-cli account remove you@gmail.com` deletes an account's local mail
and its keyring entry. To revoke access on Google's side as well, use
<https://myaccount.google.com/permissions>.

### Space on the server

Expand an account in Preferences to see **Space on the Server**. Reported usage
shows a bar and the used and total amounts. The row updates if the report arrives
while Preferences is open. When the server provides no report, the row says so.
Gmail reports its shared Google storage. IMAP and JMAP accounts report quotas when
their servers offer them. Fastmail accounts signed in through the browser also
read their IMAP quota when JMAP does not offer one, using the same OAuth session.
Outlook connected through Microsoft Graph does not
currently provide a mailbox quota report in Mailbox.

## Attachments

Use the save button beside an attachment to choose its filename and destination.
Opening an attachment uses the system's default application for its type. A
picture's **Open in Another Program** button opens the desktop's application
chooser.

## Spelling

Mailbox checks spelling as you write with the Hunspell dictionaries Ubuntu
packages: `sudo apt install hunspell-en-us` (or `hunspell-pt-pt`,
`hunspell-es` and so on), then open a new message. It also reads a pair of
files such as `en_US.aff` and `en_US.dic` from `~/.local/share/hunspell` or a
folder in `$DICPATH`, for a language Ubuntu does not package.

**Preferences > Writing > Spelling** lists the dictionaries Mailbox found and
picks the language per account. If none are installed, it says so there.
