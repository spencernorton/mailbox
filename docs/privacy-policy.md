# Mailbox privacy policy

Last updated: 25 December 2026

Mailbox is a mail and calendar app for Ubuntu, published by NorviTech
(https://norvitech.com/mailbox/). It is NorviTech's build of Penguin Mail.
It works with Microsoft accounts through Microsoft Graph, with Gmail
accounts through Google's APIs, GNOME Online Accounts or an app password,
with an Exchange server a company runs itself, and with other mail
providers over IMAP, POP3, SMTP and JMAP. It runs on
your own computer. NorviTech runs no server for Mailbox and receives none
of your mail, calendars, contacts or sign-in details. This policy explains
what Mailbox accesses, where that data goes, and how it is protected.

## What Mailbox accesses in a Microsoft account

This covers Outlook.com, Hotmail, Live and Microsoft 365 work or school
accounts. You grant access on Microsoft's own sign-in page, to NorviTech's
Microsoft Entra app. Adding an account asks for every permission Mailbox
uses, in one visit:

- `openid` and `User.Read`, to learn your address and whether the account
  is a personal one or an organization's.
- `offline_access`, to keep you signed in without asking for your password
  again.
- `Mail.ReadWrite` and `Mail.Send`, to read your messages, folders and
  drafts so it can show them; to move, flag, categorize and delete mail
  when you do so in Mailbox; to save drafts; and to send the messages you
  write.
- `MailboxSettings.ReadWrite`, to read and change your inbox rules, your
  Focused Inbox choices and your automatic reply, when you change them in
  Mailbox.
- `Calendars.ReadWrite`, to read your calendars and show your events; to
  make, change and delete events and calendars when you do so in Mailbox,
  with a Teams meeting where you ask for one; to answer a meeting
  invitation; and to let the assistant read and change
  events when you ask it.
- `Contacts.ReadWrite`, to show your contacts' names and suggest
  recipients, once you turn contacts on in Preferences, and to add or
  change a contact when you ask the assistant to.

When you add a shared mailbox to a work or school account, Mailbox also
asks for `Mail.ReadWrite.Shared` and `Mail.Send.Shared`, to read, manage
and send the shared mailbox's mail as your organization allows you to.

You may leave any of these unticked on Microsoft's screen. Mailbox then
turns off the feature that needs it and says why where you would use that
feature, with a Grant Access button that asks Microsoft again. Some
organizations let only apps an administrator approved sign in; Mailbox
then says your organization's administrator must approve it, and
[the setup guide](setup.md#microsoft-365-at-work-or-school) explains what
the administrator does.

Your mail and events are downloaded from Microsoft straight to your
computer. For these accounts Mailbox talks only to `graph.microsoft.com`
and `login.microsoftonline.com`. Microsoft's refresh token stays in your
desktop's keyring, as described below.

## What Mailbox accesses in a Google account

Mailbox signs in to Gmail in one of three ways, and you choose which when
you add the account:

- **Your own Google project.** You make a free Google Cloud project of
  your own and give Mailbox its key; the setup in Mailbox opens each page
  for you. You then grant access on Google's own sign-in page to that
  project, not to NorviTech, and Mailbox reads your mail, calendars and
  contacts through Google's Gmail, Calendar, People and Drive APIs with
  the permissions below.
- **GNOME Online Accounts.** When the Google account is already in
  Ubuntu's Online Accounts, Mailbox asks Online Accounts for a sign-in
  token and reads and sends mail over IMAP and SMTP at `imap.gmail.com`
  and `smtp.gmail.com`.
- **An app password.** Mailbox signs in over IMAP and SMTP at
  `imap.gmail.com` and `smtp.gmail.com` with an app password you make in
  your Google account, and keeps that password in your desktop's keyring.

An account added through Online Accounts or an app password reads its
calendar and contacts once you also grant access through your own Google
project; until then Mailbox shows only its mail. For such an account it
asks your project only for `contacts`, `calendar.events`,
`calendar.calendarlist`, `calendar.calendars` and `drive.file`, as listed
below, with `openid` and `email` to confirm which account signed in, and
never for your mail.

Through your own Google project, Mailbox asks for every permission it
uses, in one visit:

- `https://mail.google.com/`, to read your messages, labels and drafts so
  it can show them; to change labels, so you can archive, star, and mark
  mail read or unread; to move messages to the Trash; to save drafts and
  send the messages you write; and to erase mail permanently when you
  choose Delete Forever in the Trash.
- `gmail.settings.basic`, to read and change your automatic reply, your
  signature, and your Gmail filters, when you change them in Mailbox.
- `contacts`, to show your contacts' names and photos and suggest
  recipients, once you turn contacts on in Preferences, and to write a
  contact to Google Contacts when you ask the assistant to add or change
  one.
- `calendar.events`, to read your calendars and show your events; to make,
  change and delete events when you do so in Mailbox; to mark your answer
  to a meeting invitation; to add the events in a calendar file you open;
  to link a file you attach to an event; and to let the assistant read and
  change events when you ask it.
- `calendar.calendarlist`, to read the list of your calendars, so Mailbox
  can show more than the primary one; to change a calendar's color or hide
  it, when you do so in Mailbox; and to subscribe to a calendar by its
  address or to a public holiday calendar, when you ask.
- `calendar.calendars`, to make, rename and delete a calendar you own,
  when you ask.
- `drive.file`, to upload a file you attach to a calendar event to your
  Google Drive, and to share that file with the event's guests when you
  leave sharing on. It reaches only the files Mailbox itself put in your
  Drive, never any other file there.

You may leave any of these unticked on Google's screen. Mailbox then turns
off the feature that needs it and says why where you would use that
feature, with a Grant Access button that asks Google again.

## Where your data goes

- Your mail is downloaded from your provider straight to your computer and
  kept in a local database in your user folder: by default the last 30
  days of mail plus everything in your inbox.
- Mailbox has no server of its own. No data is sent to NorviTech or to any
  third party, and Mailbox contains no analytics, tracking or advertising.
- Mailbox connects to your mail, calendar and contacts providers: Google's
  sign-in service and its Gmail, People, Calendar and Drive APIs, or
  Gmail's IMAP and SMTP servers, for a Google account; Microsoft Graph and
  Microsoft's sign-in service for a Microsoft account; and the IMAP, POP3,
  SMTP, JMAP, CalDAV, CardDAV, ManageSieve or Exchange servers of any other
  account you add. When you subscribe to a calendar by its link, it fetches
  that link every few hours.
- **Search by Meaning** is on by default. The first time Mailbox starts
  with it on, Mailbox downloads its search model, BAAI's
  bge-small-en-v1.5 (about 130 MB), once from Hugging Face
  (`huggingface.co` and its download servers) into
  `~/.local/share/penguin-mail/models`. The download sends nothing about
  you or your mail; Hugging Face sees an ordinary download from your
  computer. The model runs on your computer, so indexing and searching
  your mail stay there. Turning **Search by Meaning** off in Preferences
  stops Mailbox using the model, and downloading it if it has not done so
  yet; delete that folder to remove a model already downloaded.
- Mailbox does not check for updates itself. APT updates it from
  NorviTech's package repository, `apt.norvitech.com`, like any other
  package on Ubuntu; the repository sees ordinary package downloads from
  your computer and nothing from Mailbox.
- When you choose to load remote images in a message, your computer fetches
  those images from wherever the sender hosted them. When you click
  Unsubscribe, Mailbox contacts the address the mailing list gave for that
  purpose.
- When **Show Sender Logos** is on under Preferences → Appearance, Mailbox
  looks up the logo a sender's domain publishes for itself (a BIMI record in
  DNS, and the picture at the address it names), once for each domain and
  only for mail that passed your own mail server's checks of the sender. The
  request names the domain and nothing about your mail.
- When **Automatic Company Logos** is on under Preferences → Appearance, your
  computer looks up a brand mark automatically as messages appear in the
  message list, open conversations, or contact cards, independent of the
  setting for remote images inside message bodies. Only the sender's canonical
  company domain is queried (never the part before the @ or anything from the
  message body). The Packages page looks up the logos of the carriers it lists
  the same way, by the carrier's own domain, such as ups.com, and never by
  anything about a package. Personal mailbox providers, privacy alias
  services, shared bulk mail relays, and private or local hosts are skipped.
  Mailbox checks the domain's BIMI DNS TXT record and its HTTPS website first;
  only if that finds no usable mark, as when a DNS filter on your network
  blocks the website, does it ask DuckDuckGo Icons or Google's favicon service
  for that domain, and never for one that does not exist. Results are cached
  locally in your user cache folder so each domain is checked rarely. Turning
  the switch off immediately cancels pending lookups and stops all domain logo
  requests.
- When you add an account from a provider other than Google or Microsoft,
  Mailbox looks for its mail servers using the part of your address after
  the @, never the whole address. For a provider it knows, such as Fastmail
  or iCloud, it asks nobody. Otherwise it asks your DNS servers for the
  domain's mail records, and stops there when they point at a provider it
  knows. If they do not, it asks the domain's own web server and Mozilla's
  Thunderbird database (autoconfig.thunderbird.net) for its mail settings,
  asks the same of the company that receives the domain's mail, and tries
  to connect to the usual mail server names at the domain. It sends your
  password only to the servers you then sign in to.
- After an account from another provider signs in, Mailbox looks for the
  same provider's calendar, contacts and rules servers (CalDAV, CardDAV and
  ManageSieve) the same way: through its own list of providers, the
  domain's DNS records and web server, and the mail server's own name. It
  signs in to one inside your address's domain with the account's login,
  and to one outside it only after you agree.
- Mailbox reads booking and order details that a sender builds into a message
  in the schema.org format, such as a flight's times or an order's tracking
  number, to show them in a card. It does this on your computer, without any
  AI model.
- Mailbox reads shipping mail for tracking numbers, delivery days and how far
  a package is, to list your packages and to tell you when one is delivered.
  It does this on your computer, without any AI model, and asks no shop or
  carrier. **Track Package** opens the carrier's or the shop's page in your
  browser, which then learns which package you looked up. Turning Packages
  off, under Plugins in Preferences, stops the reading. Two weeks after a
  package came, Mailbox deletes what the mail said of it, such as the shop,
  the item and the place. It keeps the tracking number, the carrier, the
  dates and which mails were about it until four months after the last mail
  about the package.
- **Connect USPS**, on the Packages page and under Packages in Preferences →
  Plugins, opens USPS's own settings page in your browser, where you can have
  USPS mail you when a package is delivered. You sign in there with your own
  USPS account, by USPS's own terms and privacy policy. Mailbox does not see
  your password, your account or what you choose, and tells by your mail
  whether it works. It notes on your computer when you finished the steps and
  whether you put the offer away.
- **Look Up Missing Tracking Numbers**, under Packages in Preferences →
  Plugins, is off until you turn it on. When a shop's mail has a tracking
  link and no tracking number, Mailbox then opens that link from your
  computer to find the number. The shop, and any service its link leads
  through, sees that the link was opened, by Mailbox and which version of it,
  and the internet address of your computer. Mailbox sends them no cookies,
  no sign-in and nothing else about you or your mail.
- Tasks and message actions stay on your computer. A message action hands the
  message you choose to a program you added yourself, and what that program
  does with it is up to that program.
- Mailbox has four AI features: the assistant, translation, help with
  unsubscribe pages, and reading bookings. Each is off until you choose a
  model for it, and each sends what it reads to the model chosen for it,
  which may run on your own computer or at the provider you chose. The
  assistant sends the messages it reads to answer your request, and only
  when you ask it something. **Read Bookings With the Assistant** is off
  until you turn it on under Bookings and Orders in Preferences: it then
  reads arriving messages that look like a booking and carry no details of
  their own, at most 30 a day, and sends the sender, the subject, the date,
  the message's text and its link addresses to that model. Translation
  sends the message you asked to translate, and only when you press
  Translate. Unsubscribe help sends a newsletter's unsubscribe page, its
  address, title, visible text and form fields, together with the address
  the newsletter was sent to, and only when you press Unsubscribe and
  Mailbox's own rules cannot read that page. It never sends the message
  itself. With a model running on your own computer, your mail stays on
  your computer. With the Anthropic API or Claude Code, it goes to
  Anthropic, under Anthropic's terms. The other connections on the AI page
  send it to the provider behind each one, under that provider's own terms:
  - Grok, through your Grok login, sends it to xAI.
  - GitHub Copilot, through your GitHub login, sends it to GitHub and the
    company whose model you use there.
  - OpenCode sends it to the provider of the model you pick in it.
  - API Key sends it to the provider you pick on the AI page: OpenAI, xAI,
    Google Gemini, Mistral, OpenRouter, Groq, DeepSeek, Together, Fireworks
    or Cerebras. OpenRouter passes it on to the company whose model you
    choose. Mailbox keeps each provider's key in your desktop's keyring and
    sends it only to that provider. It can also read the key from the
    provider's usual environment variable, such as `OPENAI_API_KEY`.

  Grok, Copilot and OpenCode run on your computer as the programs you
  installed, signed in as you. Mailbox starts each one for a single answer
  with only its own mail tools turned on: no shell, no file access, no web
  fetch, and none of your other servers, plugins or hooks. Copilot and
  OpenCode keep their own record of each conversation in their own folders
  on your computer, which Mailbox does not read, change or delete. Mailbox
  does not use your data to train or improve any AI model.
- **Let Other AI Apps Use Mailbox**, on the AI page, is off until you turn it
  on. Programs you run on this computer can then read, search, send, move and
  delete your mail and change your calendar, contacts and tasks through
  Mailbox, and nothing asks you first. What such a program sends on is up to
  that program.
- The assistant can search the web and read web pages. This is on for
  Claude and can be turned off under Web Search on the AI page. Each search
  sends its words to the search engine in use: Anthropic, when the
  assistant runs on Claude; Brave, when you chose Brave Search for a model
  other than Claude; the SearXNG server you named; or Keenable, when you
  chose Keenable for a model other than Claude. The words of a search come
  from your request and can include what the assistant read in your mail.
  The assistant asks you before it reads a page and shows the whole address.
  When you allow it, the site that serves the page sees a request from your
  computer, with everything in the address.
- On the AI page you can add MCP servers: programs on your computer or
  services on the web that give the assistant more tools. Mailbox adds none
  by itself. A server you add receives what the assistant sends it in each
  tool call, which can include text from your mail, and the assistant asks
  you before each call unless you chose Always Allow for that tool. What
  the server does with it is up to whoever runs the server.
- The assistant can follow skills, which are instruction folders you add
  and turn on yourself. A skill's scripts run on your computer in a sandbox
  that has no access to your mail, your keys or your home folder, and no
  network unless you allow it for that skill. The assistant asks before
  each script runs.

## How your data is protected

- **In transit.** Every connection to Google or Microsoft uses HTTPS with
  TLS. Sign-in uses OAuth 2.0 with PKCE through your web browser, so
  Mailbox never sees your Google or Microsoft password. When another mail
  server shows a certificate your computer does not trust, Mailbox stops and
  shows it to you; it goes on only if you accept that one certificate.
- **Sign-in tokens.** Google's and Microsoft's refresh tokens, the key of
  your own Google project, an IMAP or Exchange account's password, any AI
  keys, and the tokens of MCP servers you add are stored in your desktop's
  keyring (GNOME Keyring or another Secret Service). Short-lived access
  tokens are kept in memory only and never written to disk.
- **Files on disk.** The folders Mailbox keeps its data in are readable by
  your user account alone, and its configuration file is written the same
  way. Mailbox does not add its own encryption to the local mail database,
  so we recommend turning on full-disk encryption.
- **Logs.** Mailbox writes problems to your system log so they can be
  diagnosed. It masks email addresses there, keeping only their first
  letter and domain, and it never logs message text or sign-in tokens.
- **Reading mail safely.** Messages are displayed with JavaScript turned off
  and in a sandbox. Remote content is blocked twice, by a content filter and
  by the page's own security policy, so senders cannot track when you open
  a message unless you allow images for it.
- **Encryption and signatures.** OpenPGP and S/MIME are handled by your own
  GnuPG installation. Mailbox never holds your private keys or asks for
  their passphrases.
- **Updates.** APT checks the signature of NorviTech's package repository
  before it installs an update.
- **Security reports.** Vulnerabilities can be reported privately through
  GitHub, as described at https://github.com/spencernorton/mailbox/security.

## Keeping and removing data

Your data stays on your computer until you remove it. Removing an account
in Mailbox deletes its downloaded mail and its sign-in token from your
computer. Uninstalling Mailbox (`sudo apt remove mailbox`) and deleting
`~/.local/share/penguin-mail`, `~/.config/penguin-mail` and
`~/.cache/penguin-mail` removes everything else. Remove each account in
Mailbox before you uninstall it, so that its sign-in entry leaves your
keyring too; Passwords and Keys (Seahorse) lists any left behind, under
`mailrs`, `penguin-mail-imap` and `penguin-mail-google-client`.

To revoke Mailbox's access on Google's side, visit
https://myaccount.google.com/permissions, or delete your Google project in
Google Cloud. On Microsoft's side, visit
https://account.live.com/consent/Manage for a personal account, or
https://myapps.microsoft.com for a work or school account. An account
added through GNOME Online Accounts is removed in Ubuntu's Settings, and
an app password at https://myaccount.google.com/apppasswords.

## Google API Services User Data Policy

Mailbox's use and transfer of information received from Google APIs
adheres to the Google API Services User Data Policy, including the Limited
Use requirements. Data from Google APIs is used only to provide the
features you see in the app, is never sold, is never used for advertising,
and is never used to develop, improve or train generalized AI or machine
learning models.

## Changes to this policy

When Mailbox starts to access or send anything this policy does not
describe, this policy changes first, with a new date at the top, and the
release notes say so.

## Contact

This policy is also published at https://norvitech.com/mailbox/privacy/,
with NorviTech's contact address. Ask about it in
[Discussions](https://github.com/spencernorton/mailbox/discussions), or
report a security problem privately as described at
https://github.com/spencernorton/mailbox/security.
