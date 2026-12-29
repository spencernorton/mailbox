# Third-party marks

The Add Account tiles show these marks. They are their owners' trademarks and
Penguin Mail uses them only to identify the service. Files are in
`app/data/logos/` and ship in the app's resources.

| Mark | Owner | Source | File |
|---|---|---|---|
| Google "G" | Google LLC | Sign in with Google assets, <https://developers.google.com/static/identity/images/signin-assets.zip> (branding guidelines: <https://developers.google.com/identity/branding-guidelines>). The G is cut, unchanged, from the light square no-text button at 4x, and sits on a white tile. | `google.png` |
| Microsoft four squares | Microsoft Corporation | <https://learn.microsoft.com/en-us/entra/identity-platform/media/howto-add-branding-in-apps/ms-symbollockup_mssymbol_19.svg>, from Microsoft's Sign in with Microsoft branding guidelines, unaltered. Not shown yet: the Microsoft tile arrives with Microsoft sign-in. | `microsoft.svg` |
| Cloud for iCloud Mail | Penguin Mail | Drawn for this app. It is a plain cloud, not Apple's logo, which Apple's trademark guidelines do not let third parties use. | `icloud.svg` |

## Sender pictures

Mailbox bundles four small PNGs under `app/data/logos/senders/`. Each mark
identifies the company that owns the matched sender domain (and its corporate
subdomains, never hosted personal mailboxes such as gmail.com or outlook.com).
For other company domains, when **Automatic Company Logos** is on in
Preferences → Appearance, Mailbox resolves the sender's domain off the UI
thread using BIMI DNS TXT records, direct HTTPS website icons and Web App
Manifests, and a public-domain fallback (DuckDuckGo Icons, then Google Favicon
V2) when direct lookup is blocked, including when the local DNS answers a
public domain with private addresses, as a DNS filter's block does. The
fallback asks only those two services, never the blocked domain, and never
runs for a domain that does not exist. Normalized 128 x 128 PNGs are cached locally
under `~/.cache/penguin-mail/sender-logos/` and shown in the message list, open
conversation headers, and contact cards. A saved contact photo always takes
precedence, and personal or unknown senders keep native colored initials. The
row supplies the accessible sender name.

The Packages page shows the carriers' logos the same way: each is looked up by
the carrier's own domain, none is bundled, and the carrier's initials stand in
where there is none. The line names the carrier in words as well.

| Mark | Source |
|---|---|
| GitHub | [GitHub’s mark for dark backgrounds](https://github.githubassets.com/favicons/favicon-dark.svg) |
| Figma | [Figma’s app icon](https://static.figma.com/app/icon/1/favicon.svg) |
| Google and Microsoft | The artwork credited above, scaled onto white backgrounds. |

## Marks not used

- **Yahoo.** Yahoo's brand guidelines
  (<https://legal.yahoo.com/us/en/yahoo/permissions/branduseguidelines/index.html>)
  require Yahoo Brand Marketing to approve each use in advance and publish no
  logo download. The tile keeps its initial until Yahoo approves.
- **Fastmail.** The brand guidelines (<https://www.fastmail.com/policies/brand-guidelines/>)
  grant a licence only for approved purposes and say not to distribute the
  logos. Bundling them in an open-source app would break that, so the tile
  keeps its initial. Ask press@fastmail.com to change this.

## Rules kept

- Google's G stays on a white tile in light and dark mode and is never recolored.
- No mark is redrawn or recolored, and Google's is only cut out of its button. Each is scaled inside its 38 px
  tile at its own aspect ratio.
- Marks are decorative in the app: the tile's button carries the accessible name.
