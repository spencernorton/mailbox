# Plugins

A plugin adds to Penguin Mail without a rebuild. Preferences → Plugins
turns each one on or off and shows its settings. A plugin can add:

- **Folders** in the sidebar that list mail from every account and take
  mail dropped from any account, several at once (`Mailbox::Plugin`).
- **A page** of its own among the mailboxes, in place of the list and the
  conversation (`PluginMailbox::page`). Only a built-in plugin can.
- **Actions** in a conversation's More menu, in the main window and in a
  conversation opened in its own window (`win.plugin-action`).
- **Meeting providers** in the event editor's Meeting row, after the
  account's own Google Meet or Microsoft Teams (`PluginMeetingProvider`).
- **Settings** shown in Preferences → Plugins as switches, text rows and
  choice rows. Scripts get every one as a string: the value the person
  set, or else its default (`true` or `false` for a switch, the first
  option for a choice with no default).

Plugins live in `client/src/plugins/`. Every effect a folder drop or menu
action plans is a `PluginHostAction` the window carries out: a move, the
built-in unsubscribe run, a script run, a stored item or a toast. A
script's answer and a meeting provider's link are applied directly by the
window and the event editor. Stored items are rows in `plugin_items`
(`store/src/plugins.rs`).

A plugin folder lists its stored items together with every account's
folder of its linked name. Items a plugin finished (`unsubscribed`, `done`
or `dismissed`) stay listed as its history. An item goes when, in the
plugin's folder or a conversation window opened from it, you delete,
archive or mark as spam its conversation, or move it into a folder or back
to the Inbox. On Gmail, a label you add keeps the item. One message of a
longer conversation, acted on from its own menu, keeps the item too. What
a plugin does with the mail keeps the item, such as Auto-Unsubscribe's
archive or trash after it unsubscribes, a script's move or a drop on
another plugin's folder, and so does what you do in another list. The
folder's header counts every conversation it lists;
the badge counts only the open items whose conversation is outside the
Trash and Spam, plus the linked folders' mail.

## Auto-Unsubscribe

A built-in plugin, on by default. It adds the Auto-Unsubscribe folder and
a Send to Auto-Unsubscribe menu item. Dropping mail on the folder is the
consent: the dropped conversations are handled one after another, with no
questions. Closing the window does not stop the run, and the app does not
restart in the background until it ends. A conversation still being
handled when the app stopped shows as failed, "Stopped before it
finished", the next time the app starts, and can be dropped again.

Processing Mode decides where dropped mail goes:

- **Automatic** (the default): an account with a folder named by Server
  Queue Folder (`Unsubscribe Queue` unless changed) gets the mail moved
  there, with Undo, for a server-side bot to handle. Mail from the other
  accounts goes through the built-in unsubscribe, which uses the first way
  the message offers: RFC 8058 one-click, else the unsubscribe web page in
  a hidden browser, else a `mailto:` message, else an unsubscribe link in
  its body. A page that does not load within 20 seconds, or whose form
  cannot be read within 20 seconds more, is left for you to open, marked
  Needs manual confirmation; one that stops answering once its button is
  pressed fails.
- **Built-in immediate**: every account uses the built-in unsubscribe.
- **Server folder only**: every account moves the mail into its queue
  folder, and an account without one is named in a toast.

After Built-in Unsubscribe archives the message, moves it to Trash or
keeps it in place. In Automatic and Server folder only modes, Hide
Per-Account Queue Folders keeps each account's queue folder out of its own
folder list while the Auto-Unsubscribe folder shows them all.

## Meeting Links

A built-in plugin, on by default, with one setting, Personal Meeting Link.
Once it holds an `https://` link, such as a Zoom personal room, the event
editor's Meeting row offers it as a personal link named after its service
("Zoom (personal link)"), or "Meeting Link" on a host Penguin Mail does not
know. A link that is not `https://` is not offered. Picking it puts the
link in the event's location. When the location is taken, it goes in a
"Join the meeting:" line in the notes, or, on an existing event whose
notes you did not edit, after the location ("Room 2 · link"), so their
formatting stays.

Join shows for a link in the location or notes only when it belongs to a
service Penguin Mail knows: Google Meet, Microsoft Teams, Zoom, Webex, GoTo
Meeting, Jitsi Meet or Whereby. A link on another host stays a plain
location or notes line. A Zoom link counts only when it is a meeting,
start, personal room, webinar or web client link (`/j/`, `/s/`, `/my/`,
`/w/`, `/wc/`), so a series' calendar file or a support page is not Join.

## Packages

A built-in plugin, on by default. It adds the Packages page to the
sidebar: every package whose tracking number the mail of any account
gives, with the day it is due, how far it is, its numbers and the mail
that named it last. The badge counts the packages under Today.

Mailbox finds them by itself. A message whose sender or subject looks like
shipping mail is read on this computer, by rules and by the schema.org
details a shop builds into it, with no AI model and without asking a shop
or a carrier anything. Turned on for the first time, it goes over the last
six weeks. Mail in the Trash counts, since many people throw a shipping
mail out as soon as they have seen it, and mail in Spam does not. Neither
does mail whose sender's own domain did not sign it, by your mail
server's word, so a forged mail cannot put a package on the page.

Only a package with a tracking number is on the page and brings a
notification, since without one nobody could look up where it is. When a
shop's mail leaves the number out, Mailbox keeps what it says by the order
number, and the package appears once a later mail gives the number. eBay
names the carrier and no number, so its package joins the one the carrier
wrote about when each is the only one due that day.

**Look Up Missing Tracking Numbers**, in Preferences → Plugins, does not
wait for a later mail. It is off until you turn it on, because the shop
can see that the link in its mail was opened. Mailbox then follows the
"Track your package" link of such a mail in the background, by HTTPS
alone, without cookies or a sign-in, to no address on your own network and
running no script of any page. Most of these links lead to an address that
names the number, and there Mailbox stops, without opening the carrier's
page. Otherwise it reads the page at the end, and takes a number only when
there is one alone, of the form its carrier uses. A page that gives none is
looked at again after one hour, six hours and a day, and then no more.

Packages from Amazon are not on the page. Amazon's mail gives no tracking
number, its page about a package opens only to the buyer after a sign-in,
and some deliveries get no mail at all, so Mailbox could not say where one
is. The mail itself arrives and notifies you like any other.

The newest mail says where a package is:

- **Today**: due today, out for delivery, or waiting for you to pick up.
- **On the Way**: everything else that is still to come.
- **No Delivery Notice**: no mail said that it came, and it is more than
  three days late. One that was out for delivery moves here the next day,
  one waiting to be picked up after a week, and one that never had a date
  after three weeks. Mark as Delivered settles one, Mark All as Delivered
  all of them, and after two weeks they leave the page.
- **Delivered**: for 14 days after the delivery. Then the package leaves
  the page by itself, and Mailbox deletes what the mail said of it, such as
  the shop, the item and the place. It keeps the tracking number, the
  carrier, the dates and which mails were about it, so that a late mail does
  not bring it back, until four months after its last one. The mail stays
  where it is.

The carrier's logo leads each line, so you see at a glance who brings
what. It comes the way a company's logo comes to the message list, by the
carrier's own domain (ups.com) and nothing about the package, and
**Automatic Company Logos** in Preferences → Appearance turns it off. Until
a logo is there, and for a carrier Mailbox does not know, its initials
stand in for it. A package whose mail names no carrier has the sign of a
parcel. A sign before the status tells what its colour does: due today,
delivered, or held up.

**Connect USPS** has USPS tell you of a delivery. USPS mails everybody with
an account the day a package is due, and that it came only to those who
turned that on. Mailbox offers the steps over No Delivery Notice as soon as
a USPS package stands there, and Preferences → Plugins has them at any time.
They open USPS's own settings in your browser, where you sign in with your
own account and tick one box. Mailbox asks for no password, signs in
nowhere, and learns from the next delivery mail that it works. The settings
then say when the last one came, or how many packages came without one, and
the offer returns when one of those stands under No Delivery Notice.

Press a package to see the day it passed each place, copy its numbers,
open its mail, or remove it from the page. Track Package opens the
carrier's own page about it, or the shop's, in your browser. Deleting the
mail leaves the package on the page. Removing an account takes the
packages that only its mail told of.

A notification says when a package is delivered or ready to be picked up.
It takes the place of the one for the mail that brought the news, goes up
from an inbox whose own notifications are off, and opens the package when
clicked. Notify Me, in Preferences → Plugins, adds one for the day it is
out for delivery, or turns them off. Mail that was here before the plugin
was turned on brings none.

The rules are `mailrs_domain::parcel`, the reading `sync/src/account/parcels.rs`,
the rows `store/src/parcels.rs`, and the words, groups, news and looks at
a shop's page `mailrs_client::parcels`. A carrier that has to be asked for
its delivery mails has a line in `mailrs_domain::parcel::notices` and its
steps in `mailrs_client::parcels::notices`.

## External plugins

An external plugin is a folder holding a `plugin.toml`:

```
~/.config/penguin-mail/plugins/
  paperless/
    plugin.toml
    bin/drop.sh
    bin/file.sh
    bin/make_meeting.sh
```

Press Reload in Preferences → Plugins after adding or changing one. An
external plugin starts turned off. Turning one on agrees to the network
only if its manifest asks for it then: a plugin updated to ask for
`network = true` later is off until it is turned on again, and Preferences
shows "Turned off because it now asks to reach the internet" under its
name.

- Linked folders and linked manifests are followed, as Nix home-manager and
  GNU Stow install them.
- A plugin folder that is the home folder, or holds it, is refused.
- `plugin.toml` must be a file of at most 64 KiB.
- Keys Penguin Mail does not know, such as `author` or `homepage`, are
  ignored.
- A manifest that breaks a rule below is skipped, and the reason goes to
  the log.
- A plugin with the `id` of a built-in plugin is skipped with a warning in
  the log. Plugin folders that share an `id` are all skipped and logged, so
  none of them gets the switch and settings saved for that id.

A plugin written for 1.0.12-norvi.16 or earlier ran its scripts as you,
in its own folder, with your home folder, environment and network. Its
scripts run in the sandbox below instead: the plugin folder read-only, a
fresh home folder removed after each run, the system's programs only,
nothing in the environment but `PATH`, `HOME` and `LANG`, no network
unless the manifest sets `network = true` and you turn the plugin on
again, and not at all in the Flatpak, the snap or on macOS. Other changes
that can stop such a plugin: a menu item with its own `command` gets
`event` `"action"` rather than `"drop"`; standard error shares the pipe
and the 256 KiB limit with the answer, so an answer over several lines is
read only when it is the whole output; a setting `kind` other than `text`,
`bool` or `choice`, or a choice with no options or a `default` it does not
offer, gets the manifest skipped; so does the `id` `meetings`, which the
built-in Meeting Links takes; plugins that share an id are all skipped;
and a linked folder or `move_to_folder` leaves out folders the account
hides.

### plugin.toml

```toml
id = "paperless"            # required; 1 to 64 of a-z, 0-9, "-" and "_"
name = "Paperless"          # required, not blank
description = ""            # optional; shown under the name in Preferences
version = "0.1.0"           # optional, default "0.1.0"
icon = "application-x-addon-symbolic"   # optional icon name
network = false             # optional; true lets this plugin's scripts reach the internet

[[folders]]                 # zero or more sidebar folders shared by all accounts
id = "queue"                # required; same rule as the plugin id
name = "Paperless"          # required
icon = "folder-symbolic"    # optional
accepts_drop = true         # optional, default true; false makes the folder take no drops
linked_account_folder = "Paperless"     # optional; also lists every account's folder or label
                                        # of this name, and without on_drop_command a drop
                                        # moves mail there (accounts without one get a
                                        # "queued" item instead)
hide_linked_account_folders = false     # optional; keeps those folders out of each account's list
empty_title = ""            # optional; default "{folder} Is Empty", translated
empty_description = ""      # optional
on_drop_command = "bin/drop.sh"         # optional script, event "drop"

[[actions]]                 # zero or more items in a conversation's More menu
id = "file"                 # required; sent to the script as action_id
label = "Send to Paperless" # required
icon = "application-x-addon-symbolic"   # optional
command = "bin/file.sh"     # optional script, event "action"
folder_id = "queue"         # optional; without command the action is a drop on this folder,
                            # with command it is the folder_id the script and its items get

[[meeting_providers]]       # zero or more choices in the event editor's Meeting row
id = "new-room"             # required; same rule as the plugin id, and unique in the plugin
name = "New Jitsi Room"     # required, not blank
create_command = "bin/make_meeting.sh"  # required script, event "meeting"

[[settings]]                # zero or more rows in Preferences
key = "url"                 # required
label = "Server Address"    # required
description = ""            # optional; shown under a switch or choice row and as a text
                            # row's tooltip; always spoken
kind = "text"               # "text" (the default), "bool" or "choice"; any other kind is refused
default = ""                # optional; a bool is on for "true", "1" or "yes"
placeholder = ""            # optional, text only; the tooltip when there is no description
options = [["a", "Option A"], ["b", "Option B"]]   # choice only, [value, label], at least one;
                                                   # default must be empty or one of the values
```

A script path is relative to the plugin folder, without `..`, and must
still be inside the folder once links are resolved. The script must be
executable; it is started as `./<path>` from the plugin folder.

### What a script gets and gives back

The script reads one JSON object on standard input:

```json
{
  "event": "drop",
  "plugin_id": "paperless",
  "folder_id": "queue",
  "action_id": null,
  "settings": { "url": "https://paperless.example" },
  "messages": [
    {
      "account_id": 1,
      "account_email": "ann@example.com",
      "thread_id": "t1",
      "message_id": "m1",
      "subject": "Your receipt",
      "from": "Shop",
      "snippet": "Thanks for your order",
      "date": 1763900000000
    }
  ]
}
```

`event` is `"action"` and `action_id` is the action's id when a menu item
with its own `command` started the run. A menu item without one is a drop
on its folder, so that folder's script runs as a drop. `from` is the
newest sender's name, or the address when the message gives no name.
`date` is the conversation's newest message, in milliseconds since 1970.
`settings` holds every setting the manifest declares, as Preferences shows
it: a text row left alone arrives as its default or `""`, a switch as
`"true"` or `"false"`, and a choice left alone with no default, or set to
a value the manifest no longer offers, as its first option. A saved value
the manifest does not declare is not sent.

Print the answer as one line of JSON. Every key is optional:

```json
{"toast": "Sent", "triage": "archive", "move_to_folder": "Paperless", "status": "done", "summary": "Filed", "detail_url": "https://paperless.example/documents/12"}
```

- Standard output and standard error share one pipe. Penguin Mail reads the
  whole output as JSON, or else the last line that is a JSON object, so
  logging before or after the answer does no harm. Output with no JSON
  object is an empty answer. An answer with a key of the wrong type, such
  as a number for `toast`, fails the run.
- `move_to_folder` moves the mail into each account's folder of that name
  as a drop on a linked folder moves it (see Smart folders below), and
  mail in an account without one stays where it is. Without it, `triage`
  of `"archive"` or `"trash"` acts on the mail; `"none"` leaves it.
- `move_to_folder` can name a folder another plugin keeps out of the
  sidebar, such as the Unsubscribe Queue Auto-Unsubscribe hides, and mail
  a script files there goes to the server-side bot to be unsubscribed.
  Only folders the account itself hides, such as an IMAP folder nobody
  subscribes to, are left out.
- `status` stores an item for each conversation in the folder the run
  names, with `summary` as its text; an action with a `command` and no
  `folder_id` stores items no folder shows. `unsubscribed`, `done` and
  `dismissed` finish an item: it stays listed and leaves the badge. Any
  other status keeps it open, and counted while its conversation is
  outside the Trash and Spam.
- `toast` is shown, with an Open Page button for `detail_url`. A
  `detail_url` that is not an `https://` or `http://` address is dropped.
- If you close the window while the script runs, its answer is still
  carried out, though its toast may not show.
- The script must exit with status 0 within 30 seconds and print at most
  256 KiB, standard output and standard error together. Past 30 seconds it
  is stopped with every process it started, and past 256 KiB the rest of
  its output is dropped; either way the run fails. A failed script's toast
  shows its last line of output, or its exit status when it printed none.
  The limits hold for one run, and a drop or menu action on many
  conversations is one run: a script that works through them one by one
  must finish them all within the 30 seconds and print at most 256 KiB in
  all, or nothing is recorded.

### Meeting commands

A meeting provider's `create_command` runs when the person picks it in the
Meeting row. It gets `event` `"meeting"`, `folder_id` set to the
provider's id, the plugin's `settings` as any run does, no `messages`,
and the event as the editor holds it, with times in milliseconds since
1970:

```json
{
  "event": "meeting",
  "plugin_id": "jitsi",
  "folder_id": "new-room",
  "action_id": null,
  "settings": { "server": "https://meet.jit.si" },
  "messages": [],
  "meeting": {"title": "Roadmap sync", "start": 1790000000000, "end": 1790003600000, "zone": "Europe/Lisbon", "all_day": false}
}
```

It answers with the link, read the same way as any other answer:

```json
{"url": "https://meet.jit.si/roadmap-sync-4f2a"}
```

- Other keys are ignored for this event, but one of the wrong type still
  fails the run. A drop or action run gets no `meeting` key.
- While the script runs, the row shows a spinner and Save waits. The link
  then shows under the row and goes in on Save, like a Meeting Links link.
- An answer with no `url`, or one that is not `https://`, leaves the event
  without a meeting, and the row says why, as does a failed run.
- Picking something else or closing the editor stops the script, and an
  answer that arrives after is dropped. There is no step that deletes a
  meeting the service already made, so a script should not count on one.
- The script runs as its plugin is when it is picked, with the settings
  and network agreement of that moment: one whose plugin was turned off
  after the editor opened makes no link, and the row says the plugin gave
  no meeting link and goes back to None. A Meeting Links personal link the
  editor read as it opened still goes in.
- A script that calls a meeting service needs `network = true`.
- The 30-second and 256 KiB limits above apply.

### The sandbox

Scripts run in the bubblewrap sandbox the assistant's skills use:

- the system's programs, read-only;
- the plugin folder at `/skill`, read-only, as the working directory;
- `/work`, a writable home folder made for the run and removed after it;
- an empty `/tmp`;
- only `PATH`, `HOME` and `LANG` in the environment (plus `SSL_CERT_FILE`
  for a networked script in a Nix build), so no session bus;
- no network unless the manifest sets `network = true`, which Preferences
  shows as "Can reach the internet, your local network and this computer".
  A script with the network reaches the internet, the local network and
  any service listening on this computer's TCP and UDP ports, localhost
  included. It can listen for connections while it runs, and read the
  names of this computer's sockets and connections under `/proc/net`. It
  cannot open a Unix socket with `socket()` or make a Unix socket pair
  other than a stream or seqpacket one, so it cannot connect to the
  display, a session bus or another program's Unix socket.

Scripts cannot run in the Flatpak, in the snap, on macOS, or where
bubblewrap is missing or cannot start. Preferences → Plugins then shows a
Scripts Cannot Run row once a plugin with a script is installed. A script
with `network = true` runs only on x86-64 and 64-bit ARM processors; on
any other its run fails and says so. Folders,
actions and settings that need no script still work there; a plugin's
meeting choices still show in the event editor and fail when picked.

## Smart folders

A plugin does not make smart folders. To list one folder from every
account, such as Newsletters, choose New Smart Mailbox… in the main menu
and pick it under Folder in Every Account. With no other conditions and
Accounts left at All Accounts, mail dropped there moves into each
account's own folder of that name. A plugin gets a similar folder with a
`[[folders]]` entry that sets `linked_account_folder` and no
`on_drop_command`. Mail dropped on it moves the same way, out of the
Trash, Spam or the label it was picked from, though mail picked from the
Muted list stays muted. It also leaves the Inbox, wherever it was picked,
as Gmail's own Move to does: mail dropped from a search or a smart mailbox
does not stay in the Inbox with one more label. A move of mail picked from
the folder it goes to, or from a smart folder of that name, is refused
with "The mail is already there", so such mail that is also in the Inbox
stays in the Inbox. One Undo, on the toast or with Ctrl+Z while it shows,
takes the move back in every account. An account without the folder gets
a "queued" item in the plugin's folder rather than a toast naming it, and
the badge counts every conversation in the linked folders, read or not.

On IMAP and Microsoft accounts, every folder a plugin folder links to or a
smart folder lists is followed, so it is checked for new mail like a folder
the sidebar shows, at the network cost of one more folder per account.

## Known gaps

- Packages knows only what a mail says. A carrier that sends no mail when
  it delivers leaves a package under No Delivery Notice. Connect USPS has
  the steps for USPS alone; UPS My Choice and FedEx Delivery Manager have
  settings of their own.
- USPS answers no app about a private person's packages, so Mailbox cannot
  look one up in your account and goes by USPS's mail. That mail is part of
  Informed Delivery, which is for homes in the United States.
- Packages reads shipping mail in English. A shop that builds schema.org
  details into its mail is read in any language.
- A plain mail that confirms an order, with no tracking number and no
  schema.org details, starts no package; the one that says it was sent
  does.
- Package notifications need Mailbox to run, in the window or in the tray.
- Enabled scripts are not pinned by hash: a changed script runs as it now
  is.
- Plugins that share an id are all skipped and logged, not shown in
  Preferences.
- A Personal Meeting Link that is not an `https://` link is not offered,
  and Preferences does not say so.
- A plugin's switch, its agreement to the network and its saved settings
  belong to its folder name and id together. A plugin installed under
  another folder name starts with none of them, even with the same id,
  and renaming a plugin's folder resets them. Ones saved by
  1.0.12-norvi.16 or earlier belong to the id alone until they next
  change.
- Scripts inherit the files the app left open without close-on-exec, such
  as `/proc/meminfo`, `/dev/urandom` and graphics memory buffers.
- A script with the network can hold a free abstract Unix socket name
  until it exits, though it cannot listen or receive there.
- A script gets a conversation's subject, sender's name, snippet and
  date, not the message itself.
- Stored items are never trimmed: one whose conversation is no longer
  stored stays, unlisted, until its account is removed.
- Undo puts back mail an action took out of a plugin's folder, but not
  the item that went with it, so the mail shows there again only if one
  of the folder's linked folders holds it.
- On Gmail, a conversation you archive in a plugin's folder comes back to
  it when a linked label also holds it, since an archive keeps labels.
- The event editor shows no Meeting row on an event that already repeats,
  so a call joins a series only as the series is created. On one that
  exists, paste the link into the location or notes, where Join finds it.
