//! Sender email domain classification for automatic company logos.
//!
//! Only the domain part of a sender address is ever examined; the local part
//! stays on this computer. Personal freemail hosts, privacy relay services,
//! multi-tenant bulk mail relays, and non-public hosts return `None` so those
//! senders keep native initials instead of picking up the wrong brand mark.

use std::net::IpAddr;

use sha2::{Digest, Sha256};

/// A company sender domain eligible for automatic logo resolution.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SenderTarget {
    /// Canonical registrable brand domain used for caching and lookup.
    pub domain: String,
}

/// Reserved, local, and test top-level domains that never belong to a public
/// company website.
const RESERVED_TLDS: &[&str] = &[
    "arpa",
    "corp",
    "example",
    "home",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "local",
    "localdomain",
    "localhost",
    "onion",
    "private",
    "test",
];

/// Exact sending subdomains that belong to a company even though their parent
/// registrable domain is a personal mailbox service.
const EXACT_HOST_ALIASES: &[(&str, &str)] = &[
    ("email.icloud.com", "apple.com"),
    ("insideicloud.icloud.com", "apple.com"),
];

/// Personal mailbox providers, consumer ISPs, and privacy alias services.
/// Individuals at these domains keep initials (or their saved contact photo).
const PERSONAL_DOMAINS: &[&str] = &[
    "126.com",
    "163.com",
    "33mail.com",
    "addy.io",
    "aim.com",
    "aleeas.com",
    "anonaddy.me",
    "aol.com",
    "att.net",
    "bellsouth.net",
    "bk.ru",
    "btinternet.com",
    "burnermail.io",
    "charter.net",
    "comcast.net",
    "cox.net",
    "daum.net",
    "duck.com",
    "earthlink.net",
    "fastmail.com",
    "fastmail.fm",
    "free.fr",
    "freenet.de",
    "gmail.com",
    "gmx.at",
    "gmx.ch",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "googlemail.com",
    "hanmail.net",
    "hey.com",
    "hotmail.co.uk",
    "hotmail.com",
    "hotmail.de",
    "hotmail.es",
    "hotmail.fr",
    "hotmail.it",
    "icloud.com",
    "inbox.ru",
    "interia.pl",
    "libero.it",
    "list.ru",
    "live.co.uk",
    "live.com",
    "live.de",
    "live.fr",
    "mac.com",
    "mail.com",
    "mail.ru",
    "me.com",
    "mozmail.com",
    "msn.com",
    "naver.com",
    "o2.pl",
    "optonline.net",
    "orange.fr",
    "outlook.co.uk",
    "outlook.com",
    "outlook.de",
    "outlook.es",
    "outlook.fr",
    "outlook.jp",
    "passmail.net",
    "pm.me",
    "privaterelay.appleid.com",
    "proton.me",
    "protonmail.ch",
    "protonmail.com",
    "qq.com",
    "rambler.ru",
    "relay.firefox.com",
    "rocketmail.com",
    "rogers.com",
    "sapo.pt",
    "sbcglobal.net",
    "seznam.cz",
    "shaw.ca",
    "simplelogin.co",
    "simplelogin.com",
    "simplelogin.io",
    "sky.com",
    "slmail.me",
    "spectrum.net",
    "t-online.de",
    "tuta.com",
    "tuta.io",
    "tutanota.com",
    "verizon.net",
    "virginmedia.com",
    "wanadoo.fr",
    "web.de",
    "wp.pl",
    "xfinity.com",
    "yahoo.ca",
    "yahoo.co.jp",
    "yahoo.co.uk",
    "yahoo.com",
    "yahoo.de",
    "yahoo.es",
    "yahoo.fr",
    "yahoo.it",
    "yandex.com",
    "yandex.ru",
    "ymail.com",
    "zohomail.com",
];

/// Shared bulk-mail relays and multi-tenant platforms whose domain does not
/// identify the sender company.
const RELAY_DOMAINS: &[&str] = &[
    "amazonses.com",
    "ccsend.com",
    "cmail19.com",
    "cmail20.com",
    "createsend.com",
    "emarsys.net",
    "exacttarget.com",
    "helpscout.net",
    "hs-send.com",
    "hubspotemail.net",
    "intercom-mail.com",
    "list-manage.com",
    "mailchimpapp.net",
    "mailgun.net",
    "mailgun.org",
    "mandrillapp.com",
    "mcdlv.net",
    "mcsv.net",
    "mktomail.com",
    "myshopify.com",
    "postmarkapp.com",
    "rsgsv.net",
    "sendgrid.net",
    "shopifyemail.com",
];

/// Multi-tenant subdomains that send on behalf of unrelated businesses.
const RELAY_SUBDOMAIN_PARENTS: &[&str] = &["freshdesk.com", "zendesk.com"];

const RELAY_EXACT_HOSTS: &[&str] = &["bnc.salesforce.com", "messaging.squareup.com"];

/// Well-known corporate mail-only domains whose public website and brand logo
/// live on the company's primary web domain.
const BRAND_DOMAIN_ALIASES: &[(&str, &str)] = &[
    ("aexp.com", "americanexpress.com"),
    ("amazonaws.com", "amazon.com"),
    ("att-mail.com", "att.com"),
    ("doordashmail.com", "doordash.com"),
    ("dropboxmail.com", "dropbox.com"),
    ("email-marriott.com", "marriott.com"),
    ("expediamail.com", "expedia.com"),
    ("facebookmail.com", "facebook.com"),
    ("geicomail.com", "geico.com"),
    ("hiltonhonors.com", "hilton.com"),
    ("hulumail.com", "hulu.com"),
    ("hyattmail.com", "hyatt.com"),
    ("instacartmail.com", "instacart.com"),
    ("itunes.com", "apple.com"),
    ("jpmchase.com", "chase.com"),
    ("lyftmail.com", "lyft.com"),
    ("marriott-email.com", "marriott.com"),
    ("netflixmail.com", "netflix.com"),
    ("pinterestmail.com", "pinterest.com"),
    ("redditmail.com", "reddit.com"),
    ("snapchatmail.com", "snapchat.com"),
    ("spotifymail.com", "spotify.com"),
    ("tiktokmail.com", "tiktok.com"),
    ("ubermail.com", "uber.com"),
    ("uspsinformeddelivery.com", "usps.com"),
    ("venmomail.com", "venmo.com"),
];

/// Parses `address` into a canonical company logo target, or `None` when the
/// address is invalid, personal, local, or from a shared relay.
pub(crate) fn target(address: &str) -> Option<SenderTarget> {
    let trimmed = address.trim();
    let (local, raw_host) = trimmed.split_once('@')?;
    if local.is_empty() || raw_host.is_empty() || raw_host.contains('@') {
        return None;
    }
    let host = normalize_host(raw_host)?;

    if let Some((_, alias)) = EXACT_HOST_ALIASES.iter().find(|(h, _)| *h == host) {
        return Some(SenderTarget {
            domain: (*alias).to_string(),
        });
    }

    if RELAY_EXACT_HOSTS.contains(&host.as_str()) {
        return None;
    }

    let suffix = psl::suffix(host.as_bytes())?;
    // A free host such as github.io hands out names, so one made for a
    // single message would tell its owner that the message arrived.
    if suffix.typ() != Some(psl::Type::Icann) {
        return None;
    }
    let registrable = psl::domain_str(&host)?;

    if PERSONAL_DOMAINS.contains(&host.as_str()) || PERSONAL_DOMAINS.contains(&registrable) {
        return None;
    }
    if RELAY_DOMAINS.contains(&registrable) {
        return None;
    }
    if host != registrable && RELAY_SUBDOMAIN_PARENTS.contains(&registrable) {
        return None;
    }

    let domain = BRAND_DOMAIN_ALIASES
        .iter()
        .find(|(mail_dom, _)| *mail_dom == registrable)
        .map_or(registrable, |(_, brand)| *brand)
        .to_string();

    Some(SenderTarget { domain })
}

/// Validates and lower-cases an ASCII DNS hostname, rejecting IP literals,
/// reserved TLDs, and malformed labels.
fn normalize_host(raw: &str) -> Option<String> {
    let host = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return None;
    }
    if host.parse::<IpAddr>().is_ok() {
        return None;
    }
    let mut last_label = "";
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
        last_label = label;
    }
    if last_label.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if is_reserved_tld(last_label) {
        return None;
    }
    Some(host)
}

/// Safe filename stem for caching `domain` on disk.
pub(crate) fn cache_stem(domain: &str) -> String {
    let digest = Sha256::digest(domain.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Whether `ip` is a globally routable public address safe to contact from
/// automatic logo lookups. Blocks loopback, RFC 1918 LANs, Tailscale/CGNAT,
/// link-local metadata endpoints, ULAs, multicast, and documentation ranges.
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
            {
                return false;
            }
            // 0.0.0.0/8 ("this network")
            if o[0] == 0 {
                return false;
            }
            // 100.64.0.0/10 (RFC 6598 CGNAT / Tailscale)
            if o[0] == 100 && (o[1] & 0xc0) == 64 {
                return false;
            }
            // 192.0.0.0/24 (IETF protocol assignments)
            if o[0] == 192 && o[1] == 0 && o[2] == 0 {
                return false;
            }
            // 198.18.0.0/15 (benchmarking)
            if o[0] == 198 && (o[1] & 0xfe) == 18 {
                return false;
            }
            // 240.0.0.0/4 (reserved)
            if o[0] >= 240 {
                return false;
            }
            true
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let s = v6.segments();
            // Require global unicast 2000::/3 (excludes ULA fc00::/7, link-local fe80::/10, etc.)
            if (s[0] & 0xe000) != 0x2000 {
                return false;
            }
            // 2001:db8::/32 (documentation)
            if s[0] == 0x2001 && s[1] == 0x0db8 {
                return false;
            }
            // 2001:2::/48 (benchmarking)
            if s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0 {
                return false;
            }
            true
        }
    }
}

/// Whether `tld` is a reserved, local, or non-public top-level domain label.
pub(crate) fn is_reserved_tld(tld: &str) -> bool {
    RESERVED_TLDS.contains(&tld)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::*;

    #[test]
    fn normalizes_company_subdomains_and_country_tlds() {
        let delta = target("Orders@E.Delta.Com").unwrap();
        assert_eq!(delta.domain, "delta.com");

        let uk = target("orders@mail.amazon.co.uk").unwrap();
        assert_eq!(uk.domain, "amazon.co.uk");

        let icloud_official = target("noreply@insideicloud.icloud.com").unwrap();
        assert_eq!(icloud_official.domain, "apple.com");
    }

    #[test]
    fn a_carrier_is_looked_up_by_its_own_domain() {
        use mailrs_domain::parcel::Carrier;

        for carrier in [
            Carrier::Usps,
            Carrier::Ups,
            Carrier::FedEx,
            Carrier::Dhl,
            Carrier::OnTrac,
            Carrier::CanadaPost,
            Carrier::RoyalMail,
            Carrier::Evri,
            Carrier::Dpd,
            Carrier::Gls,
            Carrier::Ctt,
            Carrier::AustraliaPost,
        ] {
            let domain = carrier.domain().expect("a domain");
            let found = target(&format!("mail@{domain}")).expect("a company");
            // The Packages page compares it with the domains that arrive.
            assert_eq!(found.domain, domain);
        }
    }

    #[test]
    fn maps_known_mail_only_brand_domains() {
        for (addr, expected) in [
            ("notification@facebookmail.com", "facebook.com"),
            ("noreply@redditmail.com", "reddit.com"),
            ("no-reply@dropboxmail.com", "dropbox.com"),
            ("alerts@aexp.com", "americanexpress.com"),
            ("receipts@lyftmail.com", "lyft.com"),
            ("info@email-marriott.com", "marriott.com"),
        ] {
            let resolved = target(addr).unwrap_or_else(|| panic!("expected target for {addr}"));
            assert_eq!(resolved.domain, expected, "{addr}");
        }
    }

    #[test]
    fn a_name_anyone_can_take_on_a_free_host_has_no_logo() {
        let at = |host: &str| target(&format!("news@{host}"));
        assert!(at("offer-1234.github.io").is_none());
        assert!(at("brand.co.uk").is_some());
    }

    #[test]
    fn rejects_personal_freemail_relays_and_invalid_addresses() {
        for addr in [
            "",
            "@github.com",
            "user@",
            "a@b@github.com",
            "me@gmail.com",
            "me@outlook.com",
            "me@icloud.com",
            "me@yahoo.com",
            "me@proton.me",
            "me@privaterelay.appleid.com",
            "news@flytap.example",
            "admin@router.local",
            "ops@192.168.0.3",
            "bounce@sendgrid.net",
            "no-reply@amazonses.com",
            "support@acme.zendesk.com",
            "messenger@messaging.squareup.com",
            "user@not-a-real-tld.zzinvalidtld",
        ] {
            assert!(target(addr).is_none(), "should reject {addr}");
        }
        // Direct Zendesk corporate mail stays eligible while tenant subdomains do not.
        assert_eq!(target("billing@zendesk.com").unwrap().domain, "zendesk.com");
    }

    #[test]
    fn public_ip_guard_blocks_lan_tailscale_loopback_and_metadata() {
        for blocked in [
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(100, 100, 1, 1)), // Tailscale CGNAT
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)), // Cloud metadata
            IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6("fd7a:115c:a1e0::1".parse().unwrap()), // Tailscale ULA
            IpAddr::V6("fe80::1".parse().unwrap()),
            IpAddr::V6("::ffff:192.168.0.3".parse().unwrap()),
            IpAddr::V6("2001:db8::1".parse().unwrap()),
        ] {
            assert!(!is_public_ip(blocked), "should block {blocked}");
        }

        for allowed in [
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V4(Ipv4Addr::new(100, 128, 0, 1)),
            IpAddr::V6("2606:4700:4700::1111".parse().unwrap()),
        ] {
            assert!(is_public_ip(allowed), "should allow {allowed}");
        }
    }
}
