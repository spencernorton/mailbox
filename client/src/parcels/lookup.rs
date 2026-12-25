//! Looking up the tracking number that a shop left out of its mail. The
//! mail's "Track your package" leads to it, past a click counter or two, on
//! the carrier's own page or on one that writes it down.
//!
//! Anybody may have put that link there, so a look tells no more than that
//! somebody opened it. It sends no cookie and signs in nowhere, and it goes
//! by HTTPS alone and to no address of this computer or its network, which
//! holds for every step of the way. What it gets is text to search in, and
//! no script of it runs. The first address to name the number ends the
//! look, so the carrier behind it is not asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Local;
use mailrs_domain::booking::HttpsUrl;
use mailrs_domain::parcel::{over_https, page};
use mailrs_store::{
    Db,
    parcels::{self as store, Look},
};
use reqwest::header::{ACCEPT, LOCATION};
use reqwest::{Response, StatusCode, Url};

use crate::assistant::sources::web::{Guard, hop_client, is_local};

/// The addresses a link may lead past.
const STEPS: usize = 8;
/// The most of a page a look reads. A shop's page is a third of this.
const MOST_BYTES: usize = 1024 * 1024;
/// How long a look may take, all its steps together.
const LIMIT: Duration = Duration::from_secs(30);
/// The most looks in one go. What is left waits for the next one.
const LOOKS: usize = 20;

pub struct Lookup {
    /// `Err` says why the client could not be built, and then nobody looks.
    client: Result<reqwest::Client, String>,
    /// Whether the way may lead over this computer, where the tests run
    /// their server.
    local: bool,
    /// One look at a time, so that two events which come together do not
    /// open the same link twice.
    turn: tokio::sync::Mutex<()>,
    /// Whether the next link may be opened, which ends when the person
    /// turns the looks off or the network goes.
    allowed: AtomicBool,
}

impl Default for Lookup {
    fn default() -> Lookup {
        Lookup::build(false)
    }
}

impl Lookup {
    fn build(local: bool) -> Lookup {
        Lookup {
            client: hop_client(Guard::system(local)),
            local,
            turn: tokio::sync::Mutex::new(()),
            allowed: AtomicBool::new(true),
        }
    }

    /// Lets the looks begin, or ends them before the next link.
    pub fn allow(&self, allowed: bool) {
        self.allowed.store(allowed, Ordering::Relaxed);
    }

    /// Looks for the number of each parcel that lacks only that, and
    /// answers how many it found.
    pub async fn run(&self, db: &Db) -> mailrs_store::Result<usize> {
        let _turn = self.turn.lock().await;
        let mut found = 0;
        for _ in 0..LOOKS {
            if !self.allowed.load(Ordering::Relaxed) {
                break;
            }
            let now = Local::now();
            let (at, today) = (now.timestamp_millis(), now.date_naive());
            let waiting = db
                .read(move |c| store::to_look_at(c, at, today, mailrs_sync::parcel_day))
                .await?;
            let Some((id, page)) = waiting.into_iter().next() else {
                break;
            };
            let look = self.find(&page).await;
            let at = Local::now().timestamp_millis();
            let numbered = db
                .write(move |c| store::looked(c, id, &page, &look, at))
                .await?;
            found += usize::from(numbered);
        }
        Ok(found)
    }

    /// Follows a link to the number of the parcel it is about.
    async fn find(&self, page: &HttpsUrl) -> Look {
        let look = tokio::time::timeout(LIMIT, self.follow(page.as_str()));
        look.await.unwrap_or(Look::Nothing)
    }

    async fn follow(&self, address: &str) -> Look {
        let Ok(client) = &self.client else {
            return Look::Nothing;
        };
        let mut next = self.allowed(address);
        for _ in 0..STEPS {
            let Some(at) = next else {
                return Look::Closed;
            };
            if let Some(tracking) = page::in_address(at.as_str()) {
                return Look::Found(tracking);
            }
            if page::asks_to_sign_in(at.as_str()) {
                return Look::Closed;
            }
            let asked = client.get(at.clone()).header(ACCEPT, "text/html");
            let Ok(answer) = asked.send().await else {
                return Look::Nothing;
            };
            if !answer.status().is_redirection() {
                return read(answer).await;
            }
            let to = answer.headers().get(LOCATION);
            next = to
                .and_then(|to| at.join(to.to_str().ok()?).ok())
                .and_then(|to| self.allowed(to.as_str()));
        }
        Look::Closed
    }

    /// The address, by HTTPS, if a look may go there.
    fn allowed(&self, address: &str) -> Option<Url> {
        if self.local {
            // The tests' server has no certificate.
            let plain = address.replacen("https://127.0.0.1", "http://127.0.0.1", 1);
            return Url::parse(&plain).ok();
        }
        let address = HttpsUrl::parse(&over_https(address))?;
        let url = Url::parse(address.as_str()).ok()?;
        (url.port().is_none() && !is_local(&url)).then_some(url)
    }
}

/// Reads the page at the end of the way.
async fn read(mut answer: Response) -> Look {
    let status = answer.status();
    if !status.is_success() {
        let later = [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS];
        return match status.is_client_error() && !later.contains(&status) {
            true => Look::Closed,
            false => Look::Nothing,
        };
    }
    let address = answer.url().to_string();
    let mut bytes = Vec::new();
    while bytes.len() < MOST_BYTES {
        match answer.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) => break,
            Err(_) => return Look::Nothing,
        }
    }
    bytes.truncate(MOST_BYTES);
    let html = String::from_utf8_lossy(&bytes);
    let found = page::number(&page::Page {
        address: &address,
        text: &mailrs_mime::html::html_to_text(&html),
        links: &mailrs_mime::markup::links(&html),
    });
    found.map_or(Look::Nothing, Look::Found)
}

#[cfg(test)]
mod tests {
    use mailrs_domain::booking::Step;
    use mailrs_domain::parcel::{Carrier, Sighting};
    use mailrs_store::accounts;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const FEDEX: &str = "https://www.fedex.com/fedextrack/?trknbr=000000000012";
    const NUMBER: &str = "000000000012";

    async fn answer(server: &MockServer, at: &str, answer: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(answer)
            .mount(server)
            .await;
    }

    fn leads_to(address: &str) -> ResponseTemplate {
        ResponseTemplate::new(302).insert_header("location", address)
    }

    fn says(html: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(html, "text/html")
    }

    /// What a look at `at` on `server` brings.
    async fn look(server: &MockServer, at: &str) -> Look {
        let address = format!("{}{at}", server.uri()).replacen("http://", "https://", 1);
        let page = HttpsUrl::parse(&address).unwrap();
        Lookup::build(true).find(&page).await
    }

    fn found(look: Look) -> (String, Option<Carrier>) {
        match look {
            Look::Found(tracking) => (tracking.number, tracking.carrier),
            other => panic!("no number: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_link_is_followed_until_an_address_names_the_number() {
        let server = MockServer::start().await;
        let counted = leads_to("/t/1").insert_header("set-cookie", "visitor=1");
        answer(&server, "/click", counted).await;
        // The carrier's page is never opened: its address says it all.
        answer(&server, "/t/1", leads_to(FEDEX)).await;
        let look = look(&server, "/click").await;
        assert_eq!(found(look), (NUMBER.into(), Some(Carrier::FedEx)));
        let asked = server.received_requests().await.unwrap();
        assert_eq!(asked.len(), 2);
        for name in ["cookie", "referer", "authorization"] {
            assert!(!asked[1].headers.contains_key(name), "{name}");
        }
    }

    #[tokio::test]
    async fn the_page_at_the_end_of_the_way_is_read_for_it() {
        let server = MockServer::start().await;
        answer(&server, "/click", leads_to("/parcel")).await;
        let page = "<script>var id = '1Z999AA10123456784'</script><h1>On its way</h1>\
                    <p>Order 100012345678</p><p>Shipped with FedEx</p>\
                    <dl><dt>Tracking number</dt><dd>0000 0000 0012</dd></dl>";
        answer(&server, "/parcel", says(page)).await;
        assert_eq!(found(look(&server, "/click").await).0, NUMBER);
        // Nor is one of several numbers taken for the right one.
        let two = format!("{page}<p>Tracking number: 1Z999AA10123456784</p>");
        answer(&server, "/two", says(&two)).await;
        assert_eq!(look(&server, "/two").await, Look::Nothing);
    }

    #[tokio::test]
    async fn a_page_that_will_not_open_is_told_from_one_that_may_later() {
        let server = MockServer::start().await;
        for (at, code) in [("/gone", 404), ("/no", 403), ("/busy", 429), ("/down", 503)] {
            answer(&server, at, ResponseTemplate::new(code)).await;
        }
        answer(&server, "/orders", leads_to("/account/login")).await;
        answer(&server, "/round", leads_to("/round")).await;
        for (at, expected) in [
            ("/gone", Look::Closed),
            ("/no", Look::Closed),
            ("/busy", Look::Nothing),
            ("/down", Look::Nothing),
            ("/orders", Look::Closed),
            ("/round", Look::Closed),
        ] {
            assert_eq!(look(&server, at).await, expected, "{at}");
        }
        let asked = server.received_requests().await.unwrap();
        let of = |at: &str| asked.iter().filter(|a| a.url.path() == at).count();
        assert_eq!(of("/account/login"), 0, "nobody signs in here");
        assert_eq!(of("/round"), STEPS);
    }

    #[test]
    fn a_look_goes_by_https_and_never_near_this_computer() {
        let lookup = Lookup::default();
        let allowed = |address: &str| lookup.allowed(address).map(|url| url.to_string());
        for address in ["https://shop.example/t/1", "http://shop.example/t/1"] {
            assert_eq!(
                allowed(address).as_deref(),
                Some("https://shop.example/t/1")
            );
        }
        for address in [
            "https://127.0.0.1/",
            // A home router's address, written as one number.
            "https://3232235777/",
            "https://localhost/",
            "https://printer.local/",
            "https://shop.example:8443/",
            "http://shop.example:8080/",
            "file:///etc/hosts",
            "/t/1",
        ] {
            assert_eq!(allowed(address), None, "{address}");
        }
        let someone = ["https://dana", "shop.example/"].join("@");
        assert_eq!(allowed(&someone), None);
    }

    #[tokio::test]
    async fn a_name_that_leads_to_this_computer_is_refused() {
        // This name is in every hosts file, or in none, and is no public one.
        let page = HttpsUrl::parse("https://localhost.localdomain/t/1").unwrap();
        assert_eq!(Lookup::default().find(&page).await, Look::Nothing);
    }

    #[tokio::test]
    async fn every_parcel_that_lacks_only_its_number_is_looked_up_once() {
        let server = MockServer::start().await;
        answer(&server, "/t/1", leads_to(FEDEX)).await;
        answer(&server, "/t/2", says("<p>We are packing it.</p>")).await;
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("mail.db")).unwrap();
        let now = Local::now().timestamp_millis();
        let uri = server.uri().replacen("http://", "https://", 1);
        db.write(move |c| {
            let account = accounts::insert_account(c, "dana.reyes@example.com", 0)?;
            for (order, step) in [
                ("1", Step::Shipped),
                ("2", Step::Shipped),
                ("3", Step::Ordered),
            ] {
                let seen = Sighting {
                    order: Some(format!("100{order}")),
                    shop: Some("Example Shop".into()),
                    step: Some(step),
                    track: HttpsUrl::parse(&format!("{uri}/t/{order}")),
                    ..Sighting::new("shop.example", now)
                };
                store::file(c, account, &format!("m{order}"), &[seen])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let lookup = Lookup::build(true);
        lookup.allow(false);
        assert_eq!(lookup.run(&db).await.unwrap(), 0);
        assert!(server.received_requests().await.unwrap().is_empty());
        lookup.allow(true);
        assert_eq!(lookup.run(&db).await.unwrap(), 1);
        assert_eq!(lookup.run(&db).await.unwrap(), 0);
        let rows = db.read(store::list).await.unwrap();
        let numbers: Vec<_> = rows
            .iter()
            .filter_map(|row| row.parcel.tracking.as_deref())
            .collect();
        assert_eq!(numbers, [NUMBER]);
        let mut asked: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|asked| asked.url.path().to_string())
            .collect();
        asked.sort();
        assert_eq!(asked, ["/t/1", "/t/2"], "one that is not sent has none");
    }
}
