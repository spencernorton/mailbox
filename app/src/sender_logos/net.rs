//! Real DNS + HTTPS transport for automatic company logo lookups with strict
//! SSRF protection at the URL, redirect, proxy, and DNS resolver boundaries.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::RData;
use reqwest::header::ACCEPT;
use url::{Host, Url};

use super::discover::{DnsStatus, FetchOutcome, LogoNet};
use super::domain::{is_public_ip, is_reserved_tld};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REDIRECTS: usize = 5;

/// Standard desktop User-Agent so corporate sites do not return false-positive
/// bot 403s on routine icon lookups while leaking zero personal metadata.
const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Shared URL policy enforced on initial requests and every HTTP redirect hop.
///
/// Rejects non-HTTPS schemes, non-443 ports, URL credentials, raw IPv4/IPv6
/// literals (which bypass reqwest's custom DNS resolver), and reserved/local
/// top-level domains.
pub(crate) fn is_allowed_https_url(url: &Url) -> bool {
    if url.scheme() != "https" || !matches!(url.port(), None | Some(443)) {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(Host::Domain(raw_host)) = url.host() else {
        // Reject IPv4/IPv6 literals (including loopback, RFC 1918, IPv4-mapped).
        return false;
    };
    let host = raw_host.strip_suffix('.').unwrap_or(raw_host).to_ascii_lowercase();
    if host.is_empty() || !host.contains('.') || host.parse::<IpAddr>().is_ok() {
        return false;
    }
    let last = host.rsplit('.').next().unwrap_or("");
    if last.is_empty() || last.bytes().all(|b| b.is_ascii_digit()) || is_reserved_tld(last) {
        return false;
    }
    true
}

/// Custom `reqwest` DNS resolver that refuses every private, loopback, LAN,
/// Tailscale, link-local, or non-public address on initial requests and across
/// every HTTP redirect hop.
struct PublicOnlyResolver(Arc<TokioResolver>);

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = Arc::clone(&self.0);
        let host = name.as_str().to_string();
        Box::pin(async move {
            if let Ok(ip) = host.parse::<IpAddr>() {
                if !is_public_ip(ip) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "non-public IP address blocked",
                    )
                    .into());
                }
                return Ok(Box::new(std::iter::once(SocketAddr::new(ip, 0))) as reqwest::dns::Addrs);
            }
            let lookup = tokio::time::timeout(DNS_TIMEOUT, resolver.lookup_ip(rooted(&host)))
                .await
                .map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::TimedOut, "DNS lookup timed out")
                })??;
            let ips: Vec<IpAddr> = lookup.iter().collect();
            if ips.is_empty() || !ips.iter().all(|ip| is_public_ip(*ip)) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "host resolved to a non-public IP address",
                )
                .into());
            }
            let addrs: Vec<SocketAddr> = ips.into_iter().map(|ip| SocketAddr::new(ip, 0)).collect();
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Real network adapter for company logo resolution.
pub(crate) struct RealLogoNet {
    resolver: Arc<TokioResolver>,
    client: reqwest::Client,
}

impl RealLogoNet {
    pub(crate) fn new() -> anyhow::Result<Self> {
        let resolver = Arc::new(TokioResolver::builder_tokio()?.build()?);
        let dns = Arc::new(PublicOnlyResolver(Arc::clone(&resolver)));
        let redirect = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.stop();
            }
            if !is_allowed_https_url(attempt.url()) {
                return attempt.error("redirect to disallowed target blocked");
            }
            attempt.follow()
        });
        let client = reqwest::Client::builder()
            .dns_resolver(dns)
            .no_proxy()
            .https_only(true)
            .redirect(redirect)
            .referer(false)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()?;
        Ok(RealLogoNet { resolver, client })
    }
}

impl LogoNet for RealLogoNet {
    fn txt<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>> {
        Box::pin(async move {
            let Ok(Ok(lookup)) =
                tokio::time::timeout(DNS_TIMEOUT, self.resolver.txt_lookup(rooted(name))).await
            else {
                return Vec::new();
            };
            lookup
                .answers()
                .iter()
                .filter_map(|record| match &record.data {
                    RData::TXT(txt) => Some(
                        txt.txt_data
                            .iter()
                            .map(|part| String::from_utf8_lossy(part))
                            .collect::<String>(),
                    ),
                    _ => None,
                })
                .collect()
        })
    }

    fn dns_status<'a>(
        &'a self,
        domain: &'a str,
    ) -> Pin<Box<dyn Future<Output = DnsStatus> + Send + 'a>> {
        Box::pin(async move {
            let mut had_transient = false;
            for host in [domain.to_string(), format!("www.{domain}")] {
                match tokio::time::timeout(DNS_TIMEOUT, self.resolver.lookup_ip(rooted(&host)))
                    .await
                {
                    Ok(Ok(lookup)) => {
                        let ips: Vec<IpAddr> = lookup.iter().collect();
                        if !ips.is_empty() && ips.iter().all(|ip| is_public_ip(*ip)) {
                            return DnsStatus::Public;
                        }
                        if !ips.is_empty() {
                            // Explicitly resolves to a private/LAN/Tailscale
                            // address, as a DNS filter's block answer does.
                            return DnsStatus::Private;
                        }
                    }
                    Ok(Err(err)) => {
                        if !err.is_no_records_found() && !err.is_nx_domain() {
                            had_transient = true;
                        }
                    }
                    Err(_) => had_transient = true,
                }
            }
            // Mail-only public domains may omit web A/AAAA records while
            // publishing MX records that resolve to globally routable IPs.
            match tokio::time::timeout(DNS_TIMEOUT, self.resolver.mx_lookup(rooted(domain))).await {
                Ok(Ok(mx)) => {
                    for record in mx.answers().iter().take(2) {
                        if let RData::MX(mx_data) = &record.data {
                            let exchange = mx_data.exchange.to_utf8();
                            if exchange.is_empty() || exchange == "." {
                                continue;
                            }
                            match tokio::time::timeout(
                                DNS_TIMEOUT,
                                self.resolver.lookup_ip(rooted(&exchange)),
                            )
                            .await
                            {
                                Ok(Ok(lookup)) => {
                                    let ips: Vec<IpAddr> = lookup.iter().collect();
                                    if !ips.is_empty() && ips.iter().all(|ip| is_public_ip(*ip)) {
                                        return DnsStatus::Public;
                                    }
                                }
                                Ok(Err(err)) => {
                                    if !err.is_no_records_found() && !err.is_nx_domain() {
                                        had_transient = true;
                                    }
                                }
                                Err(_) => had_transient = true,
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    if !err.is_no_records_found() && !err.is_nx_domain() {
                        had_transient = true;
                    }
                }
                Err(_) => had_transient = true,
            }
            if had_transient {
                DnsStatus::TransientError
            } else {
                DnsStatus::Absent
            }
        })
    }

    fn fetch<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
        accept: &'a str,
        stop_after_head: bool,
    ) -> Pin<Box<dyn Future<Output = FetchOutcome> + Send + 'a>> {
        Box::pin(async move {
            let Ok(parsed) = Url::parse(url) else {
                return FetchOutcome::TransportError;
            };
            if !is_allowed_https_url(&parsed) {
                return FetchOutcome::TransportError;
            }
            let response = match self.client.get(parsed).header(ACCEPT, accept).send().await {
                Ok(resp) => resp,
                Err(_) => return FetchOutcome::TransportError,
            };
            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                return FetchOutcome::TransportError;
            }
            if !status.is_success() {
                return FetchOutcome::HttpError;
            }
            if !stop_after_head
                && response
                    .content_length()
                    .is_some_and(|len| len > max_bytes as u64)
            {
                return FetchOutcome::HttpError;
            }
            let final_url = response.url().to_string();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                let Ok(chunk) = chunk else {
                    return FetchOutcome::TransportError;
                };
                if bytes.len() + chunk.len() > max_bytes {
                    if stop_after_head {
                        let remaining = max_bytes.saturating_sub(bytes.len());
                        bytes.extend_from_slice(&chunk[..remaining]);
                        break;
                    }
                    return FetchOutcome::HttpError;
                }
                let prev_len = bytes.len();
                bytes.extend_from_slice(&chunk);
                if stop_after_head && has_head_end(&bytes[prev_len.saturating_sub(6)..]) {
                    break;
                }
            }
            FetchOutcome::Ok {
                final_url,
                content_type,
                bytes,
            }
        })
    }
}

fn rooted(host: &str) -> String {
    format!("{}.", host.strip_suffix('.').unwrap_or(host))
}

fn has_head_end(slice: &[u8]) -> bool {
    slice
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"</head>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy_blocks_ip_literals_non_443_ports_and_local_hosts() {
        for blocked in [
            "https://127.0.0.1/logo.png",
            "https://192.168.1.1/logo.png",
            "https://10.0.0.1/logo.png",
            "https://100.64.0.1/logo.png",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/logo.png",
            "https://[::ffff:192.168.1.1]/logo.png",
            "https://8.8.8.8/logo.png",
            "http://example.com/logo.png",
            "https://example.com:8443/logo.png",
            format!("https://{}@example.com/logo.png", ["user", "pass"].join(":")).as_str(),
            "https://router.local/logo.png",
            "https://intranet.internal/logo.png",
            "https://localhost/logo.png",
        ] {
            let parsed = Url::parse(blocked).expect(blocked);
            assert!(!is_allowed_https_url(&parsed), "should block {blocked}");
        }

        for allowed in [
            "https://cdn.stripe.com/icon.png",
            "https://example.com:443/favicon.ico",
            "https://icons.duckduckgo.com/ip3/amazon.com.ico",
        ] {
            let parsed = Url::parse(allowed).expect(allowed);
            assert!(is_allowed_https_url(&parsed), "should allow {allowed}");
        }
    }
}
