//! The Packages page: every parcel the mail tells of, under what the day
//! brings. It takes the place of the mail list and the conversation while
//! the plugin's row is selected in the sidebar. The words and the groups
//! come from `mailrs_client::parcels`; this draws them and does what the
//! person presses.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use chrono::{Local, NaiveDate};
use gtk::glib;
use mailrs_client::parcels::notices::{self, Offer};
use mailrs_client::parcels::{self, Card};
use mailrs_client::plugins::packages::ICON;
use mailrs_domain::parcel::{Carrier, Group};
use mailrs_domain::translate::{fill, fill_plural, gettext, with_reason};
use mailrs_domain::{AccountId, EpochMillis};
use mailrs_store::parcels as store;

use super::contacts::parts;
use crate::app::App;
use crate::ui::undo_lane::Lane;

#[cfg(test)]
pub(crate) mod checks;
pub mod connect;
mod rows;

/// Finds the logo of the company at a domain, if it is there already.
type FindLogo = Box<dyn Fn(&str) -> Option<gtk::gdk::Texture>>;

/// What the window lends the page.
pub struct Hooks {
    /// Opens a conversation in the mail.
    pub open_mail: Box<dyn Fn(AccountId, String)>,
    /// Opens the plugin's settings.
    pub settings: Box<dyn Fn()>,
    /// Tells the window that the person changed a parcel, so the count
    /// beside the row is read again.
    pub changed: Box<dyn Fn()>,
    /// The carriers' logos. The window calls [`Packages::draw_logos`] when
    /// one comes that was not there.
    pub logo: FindLogo,
}

/// How much a row has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Width {
    /// The name, how far it is, and where it is.
    Wide,
    /// Without the line that shows how far it is.
    Medium,
    /// Where it is goes under the name.
    Narrow,
}

/// What one Undo does.
type UndoRun = Box<dyn FnOnce(&Rc<Packages>)>;

struct State {
    cards: Vec<Card>,
    /// What stands over the parcels nobody reported.
    offer: Option<Offer>,
    /// The widgets of each parcel on the page, of each heading and of the
    /// offer.
    rows: HashMap<i64, rows::Row>,
    headings: Vec<rows::Heading>,
    bar: Option<connect::Bar>,
    /// The parcel whose details show.
    open: Option<i64>,
    today: NaiveDate,
    undo: Option<UndoRun>,
    generation: u64,
    loaded: bool,
}

pub struct Packages {
    app: Weak<App>,
    hooks: Hooks,
    /// The parcels, with the Undo lane under them.
    pub page: gtk::Widget,
    /// Shows the window's sidebar when it is folded away.
    pub sidebar_button: gtk::ToggleButton,
    summary: gtk::Label,
    stack: gtk::Stack,
    list: gtk::Box,
    lane: Lane,
    width: Cell<Width>,
    state: RefCell<State>,
}

impl State {
    /// Every square on the page that has a carrier's logo, or could.
    fn tiles(&self) -> impl Iterator<Item = &rows::Tile> {
        let rows = self.rows.values().map(|row| &row.tile);
        rows.chain(self.bar.iter().map(|bar| &bar.tile))
    }
}

fn now() -> EpochMillis {
    Local::now().timestamp_millis()
}

impl Packages {
    pub fn new(app: &Rc<App>, hooks: Hooks) -> Rc<Self> {
        Self::build(Rc::downgrade(app), hooks)
    }

    /// The page with no window around it. Built with a dangling `app` it
    /// reads and writes nothing, which the checks rely on.
    fn build(app: Weak<App>, hooks: Hooks) -> Rc<Self> {
        let title = parts::label(&gettext("Packages"), &["tk-title"]);
        title.set_wrap(false);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let summary = parts::label("", &["tk-sub"]);
        summary.set_wrap(false);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let titles = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Start)
            .build();
        titles.append(&title);
        titles.append(&summary);
        let sidebar_button = gtk::ToggleButton::builder()
            .child(&gtk::Image::from_icon_name("sidebar-show-symbolic"))
            .tooltip_text(gettext("Show Mailboxes"))
            .valign(gtk::Align::Start)
            .css_classes(["cts-iconbtn", "tk-headbtn", "tk-sidebtn"])
            .visible(false)
            .build();
        super::name(&sidebar_button, &gettext("Show Mailboxes"));
        let settings = gtk::Button::builder()
            .icon_name("emblem-system-symbolic")
            .tooltip_text(gettext("Package Settings"))
            .valign(gtk::Align::Start)
            .css_classes(["cts-iconbtn", "tk-headbtn"])
            .build();
        super::name(&settings, &gettext("Package Settings"));
        let head = gtk::Box::builder().css_classes(["tk-head"]).build();
        head.append(&sidebar_button);
        head.append(&titles);
        head.append(&settings);
        head.append(
            &gtk::WindowControls::builder()
                .side(gtk::PackType::End)
                .valign(gtk::Align::Start)
                .build(),
        );

        let list = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["pk-list"])
            .build();
        let status = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["tk-status"])
            .build();
        status.append(
            &gtk::Image::builder()
                .icon_name(ICON)
                .pixel_size(44)
                .css_classes(["tk-status-icon"])
                .build(),
        );
        for (words, class) in [
            (gettext("No Packages"), "tk-status-title"),
            (
                gettext(
                    "When a mail gives you the tracking number of a package, the package shows up here by itself.",
                ),
                "tk-status-body",
            ),
        ] {
            status.append(
                &gtk::Label::builder()
                    .label(words)
                    .wrap(true)
                    .justify(gtk::Justification::Center)
                    .max_width_chars(38)
                    .css_classes([class])
                    .build(),
            );
        }
        let stack = gtk::Stack::builder().vexpand(true).build();
        stack.add_named(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .vexpand(true)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
            Some("rows"),
        );
        stack.add_named(&status, Some("status"));
        let bin = adw::BreakpointBin::builder()
            .width_request(280)
            .height_request(200)
            .child(&stack)
            .vexpand(true)
            .build();
        let lane = Lane::new();
        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["tk-page"])
            .build();
        page.append(&gtk::WindowHandle::builder().child(&head).build());
        page.append(&bin);
        page.append(&lane.revealer);

        let this = Rc::new(Self {
            app,
            hooks,
            page: page.upcast(),
            sidebar_button,
            summary,
            stack,
            list,
            lane,
            width: Cell::new(Width::Wide),
            state: RefCell::new(State {
                cards: Vec::new(),
                offer: None,
                rows: HashMap::new(),
                headings: Vec::new(),
                bar: None,
                open: None,
                today: Local::now().date_naive(),
                undo: None,
                generation: 0,
                loaded: false,
            }),
        });
        this.wire(&bin, &settings);
        this
    }

    fn wire(self: &Rc<Self>, bin: &adw::BreakpointBin, settings: &gtk::Button) {
        // The last that fits counts, so the narrow one comes after.
        for (width, up_to) in [(Width::Medium, 720.0), (Width::Narrow, 500.0)] {
            let point = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                up_to,
                adw::LengthUnit::Px,
            ));
            let weak = Rc::downgrade(self);
            point.connect_apply(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.fit(width);
                }
            });
            let weak = Rc::downgrade(self);
            point.connect_unapply(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.fit(Width::Wide);
                }
            });
            bin.add_breakpoint(point);
        }
        let weak = Rc::downgrade(self);
        settings.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                (this.hooks.settings)();
            }
        });
        let weak = Rc::downgrade(self);
        self.lane.undo.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.undo();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let closed =
                key == gtk::gdk::Key::Escape && weak.upgrade().is_some_and(|this| this.close(true));
            match closed {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        self.page.add_controller(keys);
    }

    fn fit(&self, width: Width) {
        self.width.set(width);
        let state = self.state.borrow();
        state.headings.iter().for_each(|heading| heading.fit(width));
        state.rows.values().for_each(|row| row.fit(width));
        state.bar.iter().for_each(|bar| bar.fit(width));
    }

    // Reading

    /// The page came on screen.
    pub fn shown(self: &Rc<Self>) {
        self.look_for_logos();
        self.reload();
    }

    /// Asks once more for each logo that is not there. The others stay as
    /// they are, since the app may have let go of its own copy of one.
    pub fn look_for_logos(&self) {
        let state = self.state.borrow();
        let without = state.tiles().filter(|tile| !tile.has_logo());
        without.for_each(|tile| tile.draw(self));
    }

    /// Draws the logo of every carrier whose domain `which` accepts again.
    pub fn draw_logos(&self, which: impl Fn(&str) -> bool) {
        let state = self.state.borrow();
        for tile in state.tiles() {
            if tile.domain().is_some_and(&which) {
                tile.draw(self);
            }
        }
    }

    /// Reads the store again and draws what changed.
    pub fn reload(self: &Rc<Self>) {
        self.reload_then(|_| {});
    }

    fn reload_then(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let generation = {
            let mut state = self.state.borrow_mut();
            state.generation += 1;
            state.generation
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let loaded = app
                .core
                .read(|c| Ok((parcels::load(c)?, notices::load(c)?)))
                .await;
            let Some(this) = weak.upgrade() else { return };
            match loaded {
                Ok((rows, known)) => {
                    // An older read that ends later has old news.
                    if this.state.borrow().generation == generation {
                        let (today, day_of) = (Local::now().date_naive(), mailrs_sync::parcel_day);
                        let offer = notices::offer(&rows, &known, today, day_of);
                        this.show(parcels::cards(&rows, today, day_of), offer, today);
                    }
                    then(&this);
                }
                Err(err) => this.lane.say(
                    &with_reason(&gettext("Could not load packages: {reason}"), &err, &[]),
                    false,
                    || {},
                ),
            }
        });
    }

    /// Midnight moves parcels between the headings, and changes the count
    /// beside the row.
    pub fn day_may_have_turned(self: &Rc<Self>) {
        let today = Local::now().date_naive();
        let turned = std::mem::replace(&mut self.state.borrow_mut().today, today) != today;
        if !turned {
            return;
        }
        if self.state.borrow().loaded {
            self.reload();
        }
        (self.hooks.changed)();
    }

    /// Draws `cards`. Rows nobody changed keep their widgets' place, their
    /// focus and their open details.
    fn show(self: &Rc<Self>, cards: Vec<Card>, offer: Option<Offer>, today: NaiveDate) {
        let focused = self.focused();
        let before = {
            let mut state = self.state.borrow_mut();
            state.today = today;
            if state.loaded && state.cards == cards && state.offer == offer {
                return;
            }
            state.loaded = true;
            state.offer = offer;
            if !cards.iter().any(|card| Some(card.id) == state.open) {
                state.open = None;
            }
            state.rows.clear();
            state.headings.clear();
            state.bar = None;
            std::mem::replace(&mut state.cards, cards)
        };
        self.draw();
        // The row that had the keyboard keeps it, and one that left the page
        // hands it to the next.
        let Some(at) = before.iter().position(|card| Some(card.id) == focused) else {
            return;
        };
        let after = before[at..].iter().chain(before[..at].iter().rev());
        let state = self.state.borrow();
        let next = after.map(|card| card.id).find_map(|id| state.rows.get(&id));
        if let Some(line) = next.map(|row| row.line.clone()) {
            drop(state);
            line.grab_focus();
        }
    }

    fn draw(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let (cards, offer, open) = {
            let state = self.state.borrow();
            (state.cards.clone(), state.offer.clone(), state.open)
        };
        self.summary.set_label(&match cards.is_empty() {
            true => String::new(),
            false => parcels::summary(&cards),
        });
        self.stack.set_visible_child_name(match cards.is_empty() {
            true => "status",
            false => "rows",
        });
        for group in cards.chunk_by(|a, b| a.group == b.group) {
            let heading = self.heading(group);
            heading.fit(self.width.get());
            self.list.append(&heading.root);
            self.state.borrow_mut().headings.push(heading);
            if let Some(offer) = offer.as_ref().filter(|_| group[0].group == Group::Silent) {
                let bar = connect::Bar::new(self, offer);
                bar.fit(self.width.get());
                self.list.append(&bar.root);
                self.state.borrow_mut().bar = Some(bar);
            }
            let holder = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .accessible_role(gtk::AccessibleRole::List)
                .build();
            super::name(&holder, &parcels::heading(group[0].group));
            for (at, card) in group.iter().enumerate() {
                let row = rows::Row::new(self, card, at == 0);
                row.fit(self.width.get());
                row.set_open(open == Some(card.id));
                holder.append(&row.root);
                self.state.borrow_mut().rows.insert(card.id, row);
            }
            self.list.append(&holder);
        }
    }

    /// The parcel whose row holds the keyboard focus.
    fn focused(&self) -> Option<i64> {
        let focus = self.page.root().and_then(|root| root.focus())?;
        let state = self.state.borrow();
        state
            .rows
            .iter()
            .find(|(_, row)| focus == row.root || focus.is_ancestor(&row.root))
            .map(|(id, _)| *id)
    }

    // What the person presses

    /// Shows a parcel's details, or puts them away.
    fn toggle(&self, id: i64) {
        let open = self.state.borrow().open == Some(id);
        self.set_open((!open).then_some(id));
    }

    fn set_open(&self, id: Option<i64>) {
        let before = std::mem::replace(&mut self.state.borrow_mut().open, id);
        let state = self.state.borrow();
        for (at, open) in [(before.filter(|b| Some(*b) != id), false), (id, true)] {
            if let Some(row) = at.and_then(|at| state.rows.get(&at)) {
                row.set_open(open);
            }
        }
        if let (Some(id), Some(app)) = (id, self.app.upgrade()) {
            app.parcel_seen(id);
        }
    }

    /// Puts the open details away, and gives their row the focus when
    /// `focus` asks for it. Says whether any were open.
    fn close(&self, focus: bool) -> bool {
        let Some(id) = self.state.borrow().open else {
            return false;
        };
        self.set_open(None);
        let line = self
            .state
            .borrow()
            .rows
            .get(&id)
            .map(|row| row.line.clone());
        if let Some(line) = line.filter(|_| focus) {
            line.grab_focus();
        }
        true
    }

    /// Opens one parcel's details, for a click on its notification.
    pub fn show_parcel(self: &Rc<Self>, id: i64) {
        self.reload_then(move |this| {
            let line = this
                .state
                .borrow()
                .rows
                .get(&id)
                .map(|row| row.line.clone());
            let Some(line) = line else { return };
            this.set_open(Some(id));
            // The row has no place to scroll to until it is laid out.
            glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                line.grab_focus();
            });
        });
    }

    /// The screenshot hook `MAILRS_DEMO_PACKAGES`: opens the details of the
    /// parcel at `place`, counted from the top, or, with "connect", the
    /// steps of the first carrier that has some.
    pub fn demo_open(self: &Rc<Self>, place: &str) {
        let position: Option<usize> = place.parse().ok();
        let steps = Carrier::with_notices().find(|_| place == "connect");
        self.reload_then(move |this| {
            let id = position.and_then(|at| this.state.borrow().cards.get(at).map(|c| c.id));
            if let Some(id) = id {
                this.set_open(Some(id));
            }
            if let Some(carrier) = steps {
                this.connect(carrier);
            }
        });
    }

    /// Shows the steps that make `carrier` tell the person of deliveries.
    fn connect(self: &Rc<Self>, carrier: Carrier) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let weak = Rc::downgrade(self);
        connect::present(&self.page, &app, carrier, move |said| {
            if let Some(this) = weak.upgrade() {
                let said = said.unwrap_or_else(|why| why);
                this.lane.say(&said, false, || {});
                this.reload();
            }
        });
    }

    /// Puts the offer of those steps away for good.
    fn decline(self: &Rc<Self>, carrier: Carrier) {
        let again = carrier.clone();
        let undo: UndoRun =
            Box::new(move |this| this.quietly(move |c| store::decline_notices(c, &again, false)));
        let said = fill(
            &gettext("“{steps}” is still in the settings of Packages"),
            &[("steps", &notices::title(&carrier))],
        );
        self.change(
            move |c| store::decline_notices(c, &carrier, true),
            said,
            Some(undo),
        );
    }

    /// Changes the store, then reads the page again and says so. `undo`
    /// takes the change back.
    fn change(
        self: &Rc<Self>,
        change: impl FnOnce(&rusqlite::Connection) -> mailrs_store::Result<()> + Send + 'static,
        said: String,
        undo: Option<UndoRun>,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let written = app.core.write(change).await;
            let Some(this) = weak.upgrade() else { return };
            let (words, undo) = match written {
                Ok(()) => (said, undo),
                Err(err) => {
                    let said = gettext("Could not save the change: {reason}");
                    (with_reason(&said, &err, &[]), None)
                }
            };
            let undoable = undo.is_some();
            this.state.borrow_mut().undo = undo;
            let weak = Rc::downgrade(&this);
            this.lane.say(&words, undoable, move || {
                if let Some(this) = weak.upgrade() {
                    this.state.borrow_mut().undo = None;
                }
            });
            this.reload();
            (this.hooks.changed)();
        });
    }

    /// Takes the last change back while the lane still offers to.
    pub fn undo(self: &Rc<Self>) {
        let undo = self.state.borrow_mut().undo.take();
        if let Some(undo) = undo {
            self.lane.hide();
            undo(self);
        }
    }

    /// Marks parcels as delivered, or says that they are still to come.
    fn mark(self: &Rc<Self>, ids: Vec<i64>, title: &str, received: bool) {
        let count = ids.len();
        let said = match (received, count) {
            (true, 1) => fill(
                &gettext("“{title}” marked as delivered"),
                &[("title", title)],
            ),
            (true, _) => fill_plural(
                "{count} package marked as delivered",
                "{count} packages marked as delivered",
                count,
                &[("count", &count.to_string())],
            ),
            (false, _) => fill(&gettext("“{title}” is still to come"), &[("title", title)]),
        };
        let undo: Option<UndoRun> = received.then(|| {
            let ids = ids.clone();
            let run: UndoRun = Box::new(move |this| this.set_received(ids, false));
            run
        });
        self.set_open(None);
        let at = now();
        self.change(
            move |c| {
                ids.iter()
                    .try_for_each(|id| store::set_received(c, *id, received, at))
            },
            said,
            undo,
        );
    }

    /// The change alone, for an Undo, which needs no words of its own.
    fn set_received(self: &Rc<Self>, ids: Vec<i64>, received: bool) {
        let at = now();
        self.quietly(move |c| {
            ids.iter()
                .try_for_each(|id| store::set_received(c, *id, received, at))
        });
    }

    /// Takes a parcel off the page. Later mails about it keep it off.
    fn remove(self: &Rc<Self>, id: i64, title: &str) {
        let undo: UndoRun =
            Box::new(move |this| this.quietly(move |c| store::set_hidden(c, id, false)));
        self.set_open(None);
        self.change(
            move |c| store::set_hidden(c, id, true),
            fill(&gettext("“{title}” removed"), &[("title", title)]),
            Some(undo),
        );
    }

    fn quietly(
        self: &Rc<Self>,
        change: impl FnOnce(&rusqlite::Connection) -> mailrs_store::Result<()> + Send + 'static,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(err) = app.core.write(change).await {
                tracing::warn!(%err, "could not take a change to a package back");
            }
            if let Some(this) = weak.upgrade() {
                this.reload();
                (this.hooks.changed)();
            }
        });
    }
}
