//! Where a message actually came from, read off its headers.
//!
//! The From line is whatever the sender typed. These three are not: the
//! domain that handed the message to the recipient's server, the domain
//! whose key signed it, and whether the last hop was encrypted. Gmail
//! shows the same three when you open the details of a message, and they
//! are what tells a real invoice from one that only looks like it came
//! from the same company.

use mailrs_domain::Provenance;

/// Reads the three lines the details panel shows from a message's
/// headers. `header` answers a header's first value, unfolded, or `None`.
/// Every one of the three is absent for plenty of real mail, and absent is
/// an answer.
pub fn provenance(header: impl Fn(&str) -> Option<String>) -> Provenance {
    let authentication = header("Authentication-Results").unwrap_or_default();
    Provenance {
        delivered_to: None,
        reply_to: None,
        mailed_by: mailed_by(header("Return-Path").as_deref(), &authentication),
        signed_by: signed_by(&authentication),
        encrypted: encrypted(header("Received").as_deref()),
    }
}

/// The domain that handed the message over. The envelope sender says it
/// outright; failing that, the domain SPF checked.
fn mailed_by(return_path: Option<&str>, authentication: &str) -> Option<String> {
    let envelope = return_path
        .map(|path| path.trim().trim_start_matches('<').trim_end_matches('>'))
        .filter(|path| !path.is_empty());
    if let Some(domain) = envelope.and_then(domain_of) {
        return Some(domain);
    }
    // `spf=pass ... smtp.mailfrom=bounce@example.com`
    value_after(authentication, "smtp.mailfrom=").and_then(|from| domain_of(&from))
}

/// The domain whose key signed the message, as the recipient's server
/// says it checked: the first `dkim=pass` clause, by its `header.d`, or
/// the part after the `@` of its `header.i`, which is all Gmail writes.
/// The signature header is the sender's own claim, so with no verdict
/// there is no signer.
fn signed_by(authentication: &str) -> Option<String> {
    let domain = authentication
        .split(';')
        .map(str::trim_start)
        .filter(|clause| clause.starts_with("dkim=pass"))
        .find_map(|clause| {
            value_after(clause, "header.d=").or_else(|| {
                let signer = value_after(clause, "header.i=")?;
                signer
                    .rsplit_once('@')
                    .map(|(_, domain)| domain.to_string())
            })
        })?;
    Some(domain.trim_end_matches('.').to_ascii_lowercase())
}

/// Whether the last hop used TLS. `Received` records how the server took
/// the message: ESMTPS and ESMTPSA are the TLS ones, and a parenthesized
/// `using TLSv1.3` says so outright.
fn encrypted(received: Option<&str>) -> Option<bool> {
    let received = received?;
    let lower = received.to_ascii_lowercase();
    if lower.contains("using tls") || lower.contains("version=tls") {
        return Some(true);
    }
    let with = lower
        .split_whitespace()
        .skip_while(|word| *word != "with")
        .nth(1)?;
    // `esmtps`, `esmtpsa`, and Microsoft's `smtps`. Plain `esmtp` is not.
    Some(with.starts_with("esmtps") || with.starts_with("smtps"))
}

/// The part of an address after the `@`, lower case.
fn domain_of(address: &str) -> Option<String> {
    let (_, domain) = address.rsplit_once('@')?;
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    (!domain.is_empty() && domain.contains('.')).then_some(domain)
}

/// The word after `key` in a header, up to the next space or semicolon.
fn value_after(header: &str, key: &str) -> Option<String> {
    let at = header.find(key)? + key.len();
    let rest = &header[at..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == ';')
        .unwrap_or(rest.len());
    let found = rest[..end].trim();
    (!found.is_empty()).then(|| found.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_envelope_sender_names_who_mailed_it() {
        assert_eq!(
            mailed_by(Some("<cf-bounce@notify.cloudflare.com>"), ""),
            Some("notify.cloudflare.com".into())
        );
        // Angle brackets are optional, and the case does not matter.
        assert_eq!(
            mailed_by(Some("Bounce@Example.COM"), ""),
            Some("example.com".into())
        );
    }

    #[test]
    fn spf_names_who_mailed_it_when_there_is_no_envelope_sender() {
        let authentication = "mx.google.com; spf=pass (google.com: domain of \
                              bounce@mail.example.org designates 1.2.3.4) \
                              smtp.mailfrom=bounce@mail.example.org";
        assert_eq!(
            mailed_by(None, authentication),
            Some("mail.example.org".into())
        );
        // An empty envelope sender is a bounce, and says nothing.
        assert_eq!(mailed_by(Some("<>"), ""), None);
    }

    #[test]
    fn only_a_checked_dkim_pass_names_the_signer() {
        // The signature header says paypal.com; nobody checked it.
        assert_eq!(signed_by(""), None);
        for failed in [
            "mx.google.com; dkim=fail header.i=@paypal.com",
            "mx.google.com; dkim=fail header.d=paypal.com",
        ] {
            assert_eq!(signed_by(failed), None, "{failed}");
        }
        assert_eq!(
            signed_by("mx.google.com; dkim=pass header.d=real.example"),
            Some("real.example".into())
        );
    }

    #[test]
    fn a_forged_signature_header_with_no_verdict_shows_no_signer() {
        let p = provenance(|name| {
            (name == "DKIM-Signature").then(|| "v=1; d=paypal.com; s=k1".to_string())
        });
        assert_eq!(p.signed_by, None);
    }

    #[test]
    fn received_says_whether_the_last_hop_was_encrypted() {
        assert_eq!(
            encrypted(Some(
                "from mail.example.com by mx.google.com with ESMTPS id 4"
            )),
            Some(true)
        );
        assert_eq!(
            encrypted(Some("from a by b with ESMTPSA id 7 (version=TLS1_3)")),
            Some(true)
        );
        assert_eq!(
            encrypted(Some("from a by b with ESMTP id 9")),
            Some(false),
            "plain ESMTP is not TLS"
        );
        assert_eq!(
            encrypted(Some("by mx.example (Postfix) id 3 (using TLSv1.3)")),
            Some(true)
        );
        assert_eq!(encrypted(None), None);
    }

    #[test]
    fn a_domain_needs_a_dot_and_something_before_it() {
        assert_eq!(domain_of("someone@example.com"), Some("example.com".into()));
        assert_eq!(domain_of("someone@localhost"), None);
        assert_eq!(domain_of("someone@"), None);
        assert_eq!(domain_of("nobody"), None);
        assert_eq!(domain_of("a@example.com."), Some("example.com".into()));
    }
}
