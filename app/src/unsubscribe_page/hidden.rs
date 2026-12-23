//! The hidden page that loads a real unsubscribe page, whatever engine
//! stands behind it: WebKitGTK on Linux ([`super::webkit`]) and WKWebView
//! on macOS ([`super::wkwebview`]).
//!
//! The view is never put in a window and never shown. It runs on a
//! network session of its own, so the cookies a newsletter's provider
//! sets never meet the ones a message's remote images set, and the
//! session is ephemeral, so nothing it collects outlives the run.
//! Downloads, pop-ups, dialogs and every permission request are refused
//! before the page can ask.
//!
//! Two scripts do all the work in the page. [`EXTRACT`] reads the page
//! into a [`PageForm`] and leaves each control marked with the id it
//! reported, and [`SUBMIT`] finds those ids again to fill, tick and
//! press. Neither hands back markup, and the only text that goes in is
//! the address the newsletter was sent to, checked here one last time
//! before a key is typed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use futures::channel::oneshot;
use futures::future::{Either, LocalBoxFuture, select};
use gtk::glib;
use mailrs_domain::translate::gettext;

use mailrs_client::unsubscribe_page::{Answer, Browser, PageError, PageForm, Plan};

/// How long a page has to load before the run gives up on it.
const LIMIT: Duration = Duration::from_secs(20);
/// How long a page that has loaded gets before a script reads it. Many
/// of these pages draw their form from JavaScript after the load ends.
const SETTLE: Duration = Duration::from_millis(500);

/// The pauses the run gives a page. [`Hidden::new`] uses the real ones;
/// a check that reads pages off the disk passes shorter ones to
/// [`Hidden::with_waits`], whose fixtures keep the same order of events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waits {
    /// See `SETTLE`.
    pub settle: Duration,
    /// See `AGAIN`.
    pub again: Duration,
    /// How long a script has to answer: `LIMIT`, as a load has.
    pub script: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Waits {
            settle: SETTLE,
            again: AGAIN,
            script: LIMIT,
        }
    }
}
/// How long a press has to take the page somewhere. Past this the page
/// answered where it stands, which is as common as posting a form.
const AFTER: Duration = Duration::from_secs(5);
/// How long a page that said nothing after the press gets before it is
/// read once more. A page that fetches its answer may still show
/// "Sending…" when the first read comes.
const AGAIN: Duration = Duration::from_millis(1500);
/// How often a page that has been pressed and gone nowhere yet is
/// looked at again.
const GLANCE: Duration = Duration::from_millis(200);

const EXTRACT: &str = include_str!("extract.js");
const SUBMIT: &str = include_str!("submit.js");
/// How much visible text the page holds. A page that answered where it
/// stands holds a different amount from the page that was pressed.
const LENGTH: &str = "String(document.body ? document.body.innerText.length : 0)";

/// What an engine does for the run: load an address, say where it stands,
/// and run a script for its answer as a string. It reports loads starting,
/// finishing and failing, and the page's alerts, to the [`State`] it was
/// started with.
pub trait Engine {
    fn start(state: Rc<State>) -> Self;
    fn load(&self, url: &str);
    fn at(&self) -> String;
    fn run(&self, script: &str) -> LocalBoxFuture<'_, Result<String, String>>;
}

/// What the engine's handlers and the run both have to know.
#[derive(Default)]
pub struct State {
    /// Set once the first page has finished loading. Until then the
    /// chain of redirects an unsubscribe link starts may go wherever it
    /// likes, including to another site.
    settled: Cell<bool>,
    /// Set while a submission is on its way. Everything the press sets
    /// off belongs to it, which covers a form posting to its provider's
    /// own domain and the redirect that often follows.
    pressing: Cell<bool>,
    /// What the page's alerts said during the press. Some pages announce
    /// the result in an alert rather than on the page itself.
    alerts: RefCell<Vec<String>>,
    /// Whoever is waiting for the page to start loading.
    starting: RefCell<Option<oneshot::Sender<()>>>,
    /// Whoever is waiting for the page to finish loading.
    waiting: RefCell<Option<oneshot::Sender<Result<(), String>>>>,
    /// Whether the address the run was given is on this network itself, as
    /// a company's own list can be.
    local: Cell<bool>,
}

/// Whether `address` names this computer or a device on its network.
/// Known gap: a public name that resolves to a private address does not
/// count.
pub fn on_this_network(address: &str) -> bool {
    use crate::sender_logos::domain::{is_public_ip, is_reserved_tld};
    match url::Url::parse(address)
        .ok()
        .as_ref()
        .and_then(url::Url::host)
    {
        Some(url::Host::Ipv4(ip)) => !is_public_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => !is_public_ip(ip.into()),
        Some(url::Host::Domain(name)) => name
            .trim_end_matches('.')
            .rsplit_once('.')
            .is_none_or(|(_, last)| is_reserved_tld(last)),
        None => false,
    }
}

impl State {
    /// Whether the page may go to `address`: while the first page is still
    /// settling, and while a submission is on its way. A page that goes
    /// somewhere on its own, once it has been read and before anything
    /// was pressed, is a page taking the reader out of the run. A page out
    /// on the internet never leads to this network, where a router's own
    /// form would be read and pressed like any other.
    pub fn may_navigate(&self, address: &str) -> bool {
        (!self.settled.get() || self.pressing.get())
            && (self.local.get() || !on_this_network(address))
    }

    /// Whether a confirm() the page asks gets OK. The person already said
    /// yes in the app's own dialog, so during a press the page's question
    /// gets OK; answered Cancel, as an engine does when nobody answers,
    /// the page never acts. Outside a press nothing is agreed to.
    pub fn confirms(&self) -> bool {
        self.pressing.get()
    }

    /// Keeps what an alert said, since some pages say the result there.
    pub fn alerted(&self, message: String) {
        self.alerts.borrow_mut().push(message);
    }

    /// Hands whoever is waiting the news that a load started.
    pub fn started(&self) {
        if let Some(tell) = self.starting.borrow_mut().take() {
            let _ = tell.send(());
        }
    }

    /// The first page and its redirects are done.
    pub fn finished(&self) {
        self.settled.set(true);
        self.arrived(Ok(()));
    }

    /// Hands whoever is waiting the news that the page stopped loading.
    pub fn arrived(&self, answer: Result<(), String>) {
        if let Some(tell) = self.waiting.borrow_mut().take() {
            let _ = tell.send(answer);
        }
    }
}

/// The hidden page and the run that drives it.
pub struct Hidden<E> {
    engine: E,
    state: Rc<State>,
    waits: Waits,
}

impl<E: Engine> Default for Hidden<E> {
    fn default() -> Hidden<E> {
        Hidden::new()
    }
}

impl<E: Engine> Hidden<E> {
    pub fn new() -> Hidden<E> {
        Hidden::with_waits(Waits::default())
    }

    pub fn with_waits(waits: Waits) -> Hidden<E> {
        let state = Rc::new(State::default());
        Hidden {
            engine: E::start(Rc::clone(&state)),
            state,
            waits,
        }
    }

    /// Takes the place of whoever was waiting for a load, and hands back
    /// the way to hear about the next one.
    fn watch(&self) -> oneshot::Receiver<Result<(), String>> {
        let (tell, hear) = oneshot::channel();
        *self.state.waiting.borrow_mut() = Some(tell);
        hear
    }

    /// The same, for the moment a load starts rather than ends.
    fn watch_start(&self) -> oneshot::Receiver<()> {
        let (tell, hear) = oneshot::channel();
        *self.state.starting.borrow_mut() = Some(tell);
        hear
    }

    /// Whether the press took the page somewhere, waited out in slices
    /// rather than in one go.
    ///
    /// A page that answers where it stands never sets off at all, and
    /// waiting [`AFTER`] out for it would put five seconds between the
    /// person's yes and the answer. Such a page says it has answered by
    /// holding a different amount of text from the page that was
    /// pressed, so the run glances at the text between slices and stops
    /// as soon as it changes. A navigation still wins: it is looked for
    /// first, and a page being replaced changes its text too.
    async fn went(&self, mut hear: oneshot::Receiver<()>, before: usize) -> bool {
        let mut left = AFTER;
        loop {
            match hear.try_recv() {
                Ok(Some(())) => return true,
                // Nobody is left to say the page set off.
                Err(_) => return false,
                Ok(None) => {}
            }
            // A page mid-navigation may answer nothing at all, and that
            // is not an answer where it stands.
            match self
                .run(LENGTH)
                .await
                .map(|now| now.trim().parse::<usize>())
            {
                Ok(Ok(now)) if now != before => return false,
                // A hung page makes each glance wait a script's limit; only a navigation is left to see.
                Err(PageError::Timeout) => return matches!(hear.try_recv(), Ok(Some(()))),
                _ => {}
            }
            let Some(rest) = left.checked_sub(GLANCE) else {
                return false;
            };
            left = rest;
            glib::timeout_future(GLANCE).await;
        }
    }

    /// How much visible text the page holds, or nothing when it would
    /// not say.
    async fn length(&self) -> Option<usize> {
        self.run(LENGTH).await.ok()?.trim().parse().ok()
    }

    /// Waits for the page to stop loading, for at most `limit`.
    async fn arrive(
        &self,
        hear: oneshot::Receiver<Result<(), String>>,
        limit: Duration,
    ) -> Result<(), PageError> {
        match select(hear, glib::timeout_future(limit)).await {
            Either::Left((Ok(Ok(())), _)) => Ok(()),
            Either::Left((Ok(Err(why)), _)) => Err(PageError::Load(why)),
            Either::Left((Err(_), _)) => Err(PageError::Load(gettext("the view went away"))),
            Either::Right(_) => Err(PageError::Timeout),
        }
    }

    /// Runs `script` in the page, for at most `script` of the waits: a
    /// page whose script hangs its web process never answers.
    async fn run(&self, script: &str) -> Result<String, PageError> {
        let limit = glib::timeout_future(self.waits.script);
        match select(self.engine.run(script), limit).await {
            Either::Left((answer, _)) => answer.map_err(PageError::Script),
            Either::Right(_) => Err(PageError::Timeout),
        }
    }

    async fn read(&self) -> Result<PageForm, PageError> {
        let json = self.run(EXTRACT).await?;
        serde_json::from_str(&json).map_err(|err| PageError::Script(err.to_string()))
    }

    /// What the page says once the press has had its moment. A press
    /// posts the form or answers where it stands, and a page that goes
    /// nowhere is not a failure: whatever it shows afterwards is what
    /// gets read either way.
    async fn pressed(
        &self,
        answer: Result<String, PageError>,
        started: oneshot::Receiver<()>,
        landed: oneshot::Receiver<Result<(), String>>,
        before: usize,
    ) -> Result<PageForm, PageError> {
        held(&answer?)?;
        if self.went(started, before).await {
            // The press took the page somewhere, and where it lands has
            // the same twenty seconds the first page had.
            self.arrive(landed, LIMIT).await?;
        }
        glib::timeout_future(self.waits.settle).await;
        let mut page = self.read().await?;
        let alerts = self.state.alerts.take();
        if !alerts.is_empty() {
            page.text.push('\n');
            page.text.push_str(&alerts.join("\n"));
        }
        Ok(page)
    }
}

impl<E: Engine> Browser for Hidden<E> {
    fn load(&self, url: &str) -> Answer<'_, Result<PageForm, PageError>> {
        let url = url.to_string();
        Box::pin(async move {
            self.state.settled.set(false);
            self.state.pressing.set(false);
            self.state.local.set(on_this_network(&url));
            let settled = self.watch();
            self.engine.load(&url);
            self.arrive(settled, LIMIT).await?;
            glib::timeout_future(self.waits.settle).await;
            self.read().await
        })
    }

    fn at(&self) -> String {
        self.engine.at()
    }

    fn reread(&self) -> Answer<'_, Result<PageForm, PageError>> {
        Box::pin(async move {
            glib::timeout_future(self.waits.again).await;
            self.read().await
        })
    }

    fn submit(&self, plan: &Plan, address: &str) -> Answer<'_, Result<PageForm, PageError>> {
        let script = orders(plan, address);
        Box::pin(async move {
            let script = script?;
            // Read before the press, so that a page which answers where
            // it stands can be told from one still thinking about it.
            let before = self.length().await.unwrap_or_default();
            let started = self.watch_start();
            let landed = self.watch();
            self.state.alerts.borrow_mut().clear();
            self.state.pressing.set(true);
            let answer = self.run(&script).await;
            let page = self.pressed(answer, started, landed, before).await;
            self.state.pressing.set(false);
            page
        })
    }
}

/// The script that carries out one plan. The address is checked here
/// once more, so a plan that would type anything else never reaches the
/// page, whoever wrote it.
fn orders(plan: &Plan, address: &str) -> Result<String, PageError> {
    if plan.fill.iter().any(|(_, text)| text != address) {
        return Err(PageError::Script(gettext(
            "the plan would type something other than the address",
        )));
    }
    let plan = serde_json::to_string(plan)
        .map_err(|err| PageError::Script(format!("the plan would not write out: {err}")))?;
    let quoted = serde_json::to_string(&plan)
        .map_err(|err| PageError::Script(format!("the plan would not write out: {err}")))?;
    Ok(format!("({SUBMIT})({quoted})"))
}

/// What the submission script says the page still holds. A page that
/// rebuilt itself between the reading and the press loses the ids, and
/// then nothing was pressed and the run says so.
fn held(answer: &str) -> Result<(), PageError> {
    #[derive(serde::Deserialize)]
    struct Done {
        missing: Vec<usize>,
    }
    let done: Done = serde_json::from_str(answer)
        .map_err(|err| PageError::Script(format!("the page answered {answer:?}: {err}")))?;
    if done.missing.is_empty() {
        return Ok(());
    }
    Err(PageError::Changed)
}

#[cfg(all(test, target_os = "linux"))]
impl<E> Hidden<E> {
    pub fn engine(&self) -> &E {
        &self.engine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_page_never_leads_to_this_network() {
        let state = State::default();
        for inside in [
            // A home router's address, written as one number.
            "http://3232235777/apply",
            "http://127.0.0.1:631/",
            "http://[::1]/",
            "http://localhost:8080/",
            "http://router/",
            "http://nas.local/",
            "http://wiki.intranet/",
            "http://wiki.private/",
        ] {
            assert!(on_this_network(inside), "{inside}");
            assert!(!state.may_navigate(inside), "{inside}");
        }
        assert!(state.may_navigate("https://news.example.com/gone"));
        // A list on this network may move around in it.
        state.local.set(true);
        assert!(state.may_navigate("http://nas.local/lists/gone"));
    }

    /// An engine whose page never answers a script, as one whose script
    /// hangs its web process.
    struct Hung;

    impl Engine for Hung {
        fn start(_: Rc<State>) -> Hung {
            Hung
        }
        fn load(&self, _: &str) {}
        fn at(&self) -> String {
            String::new()
        }
        fn run(&self, _: &str) -> LocalBoxFuture<'_, Result<String, String>> {
            Box::pin(futures::future::pending())
        }
    }

    #[test]
    fn a_script_the_page_never_answers_ends_as_a_timeout() {
        let page = Hidden::<Hung>::with_waits(Waits {
            settle: Duration::ZERO,
            again: Duration::ZERO,
            script: Duration::from_millis(50),
        });
        // Far past the script's limit: a read still waiting then waits for ever.
        let read = glib::MainContext::new().block_on(async {
            match select(page.reread(), glib::timeout_future(Duration::from_secs(5))).await {
                Either::Left((read, _)) => Some(read),
                Either::Right(_) => None,
            }
        });
        assert_eq!(read, Some(Err(PageError::Timeout)), "the read hung");
    }

    /// An engine whose page answers the glance before the press and the
    /// press itself, then never again, as one whose button sets off a
    /// script that hangs its web process.
    struct HangsOncePressed(RefCell<Vec<&'static str>>);

    impl Engine for HangsOncePressed {
        fn start(_: Rc<State>) -> HangsOncePressed {
            HangsOncePressed(RefCell::new(vec![r#"{"missing":[]}"#, "10"]))
        }
        fn load(&self, _: &str) {}
        fn at(&self) -> String {
            String::new()
        }
        fn run(&self, _: &str) -> LocalBoxFuture<'_, Result<String, String>> {
            match self.0.borrow_mut().pop() {
                Some(answer) => Box::pin(futures::future::ready(Ok(answer.to_string()))),
                None => Box::pin(futures::future::pending()),
            }
        }
    }

    #[test]
    fn a_page_that_stops_answering_once_pressed_is_not_glanced_at_again() {
        let page = Hidden::<HangsOncePressed>::with_waits(Waits {
            settle: Duration::ZERO,
            again: Duration::ZERO,
            script: Duration::from_millis(50),
        });
        // Glancing on would take AFTER's 5 s in pauses alone, and a whole
        // script limit per glance on a real page.
        let pressed = glib::MainContext::new().block_on(async {
            let press = page.submit(&Plan::default(), "me@example.com");
            match select(press, glib::timeout_future(Duration::from_secs(3))).await {
                Either::Left((pressed, _)) => Some(pressed),
                Either::Right(_) => None,
            }
        });
        assert_eq!(
            pressed,
            Some(Err(PageError::Timeout)),
            "glanced on at a hung page"
        );
    }
}
