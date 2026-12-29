//! The page on its own, inside the one GTK test: a parcel in each group, in
//! windows as wide as a desk and as narrow as a phone.

use std::cell::{Cell, RefCell};
use std::rc::Weak;
use std::time::Duration;

use mailrs_client::parcels::Mail;
use mailrs_client::parcels::notices::Standing;
use mailrs_domain::booking::{Day, Step};
use mailrs_domain::parcel::{Coming, Due, Notices, Parcel, Sighting, Tracking, Trouble};
use mailrs_store::parcels::Row;

use super::*;
use crate::ui::composer::fixes::{descendants, press, spin, spin_until};

const DAY: i64 = 24 * 60 * 60 * 1000;

/// What the page asked the window for.
type Asked = Rc<RefCell<Vec<String>>>;

fn hooks(asked: &Asked) -> Hooks {
    let (mail, settings) = (Rc::clone(asked), Rc::clone(asked));
    Hooks {
        open_mail: Box::new(move |account, thread| {
            mail.borrow_mut().push(format!("mail {account} {thread}"));
        }),
        settings: Box::new(move || settings.borrow_mut().push("settings".into())),
        changed: Box::new(|| {}),
        logo: Box::new(|_| None),
    }
}

/// A parcel last heard of `ago` days ago and due `due` days from today.
fn parcel(id: i64, title: &str, step: Step, ago: i64, due: Option<i64>) -> (Row, Option<Mail>) {
    let today = Local::now().date_naive();
    let on = |days| Day::of(today + chrono::Duration::days(days));
    let seen = Sighting {
        shop: Some("Example Shop".into()),
        order: Some(format!("100{id}")),
        title: Some(title.into()),
        tracking: Some(Tracking {
            number: "1Z999AA10123456784".into(),
            carrier: Some(Carrier::Ups),
        }),
        step: Some(step),
        due: due.map(|days| Due {
            first: on(days),
            last: on(days),
            from: None,
            by: Some(21 * 60),
        }),
        ..Sighting::new("shop.example", now() - ago * DAY)
    };
    let row = Row {
        id,
        parcel: Parcel::new(&seen),
        hidden: false,
        told: None,
    };
    let mail = Mail {
        account_id: 1,
        thread_id: format!("t{id}"),
    };
    (row, Some(mail))
}

fn parcels() -> Vec<(Row, Option<Mail>)> {
    vec![
        parcel(1, "Desk lamp", Step::OutForDelivery, 0, Some(0)),
        parcel(2, "Wool socks", Step::Shipped, 1, Some(2)),
        parcel(
            3,
            "A garden hose with a name far longer than any row has room for",
            Step::Shipped,
            1,
            Some(3),
        ),
        parcel(4, "Tea kettle", Step::Shipped, 9, Some(-6)),
        parcel(5, "Picture frame", Step::Delivered, 1, None),
    ]
}

/// Puts `parcels` on the page of a person who has not turned on the mails
/// of any carrier.
fn put(page: &Rc<Packages>, parcels: &[(Row, Option<Mail>)]) {
    let (today, day_of) = (Local::now().date_naive(), mailrs_sync::parcel_day);
    let known: Vec<_> = Carrier::with_notices()
        .map(|carrier| (carrier, Notices::default()))
        .collect();
    let offer = notices::offer(parcels, &known, today, day_of);
    page.show(parcels::cards(parcels, today, day_of), offer, today);
}

fn show(page: &Rc<Packages>, parcels: &[(Row, Option<Mail>)]) {
    put(page, parcels);
    spin(Duration::from_millis(100));
}

/// Puts the parcels of these checks, which all come with UPS, on a page.
pub(crate) fn fill(page: &Rc<Packages>) {
    put(page, &parcels());
}

/// Which of them have the carrier's logo.
pub(crate) fn logos(page: &Packages) -> Vec<bool> {
    let state = page.state.borrow();
    (1..=5).map(|id| state.rows[&id].tile.has_logo()).collect()
}

/// The page with every parcel on it, in a window `width` wide.
fn page(width: i32) -> (adw::Window, Rc<Packages>, Asked) {
    let asked = Asked::default();
    let page = Packages::build(Weak::new(), hooks(&asked));
    show(&page, &parcels());
    let window = adw::Window::builder()
        .default_width(width)
        .default_height(850)
        .content(&page.page)
        .build();
    window.present();
    spin(Duration::from_millis(400));
    (window, page, asked)
}

fn line(page: &Packages, id: i64) -> gtk::Button {
    page.state.borrow().rows[&id].line.clone()
}

fn open(page: &Packages) -> Vec<i64> {
    let state = page.state.borrow();
    let mut open: Vec<i64> = state
        .rows
        .iter()
        .filter(|(_, row)| row.root.has_css_class("open"))
        .map(|(id, _)| *id)
        .collect();
    open.sort_unstable();
    assert_eq!(open.first().copied(), state.open);
    open
}

/// The words on screen with this style class, from the top.
fn said(page: &Packages, class: &str) -> Vec<String> {
    let top = |label: &gtk::Label| {
        let at = label.compute_point(&page.page, &gtk::graphene::Point::zero());
        at.map_or(0, |at| at.y() as i32)
    };
    let mut labels: Vec<gtk::Label> = descendants(&page.page)
        .into_iter()
        .filter(|w| w.has_css_class(class) && w.is_mapped())
        .filter_map(|w| w.downcast().ok())
        .collect();
    labels.sort_by_key(top);
    labels.iter().map(|l| l.label().to_string()).collect()
}

fn the_groups_come_in_order() {
    let (window, page, _) = page(1000);
    assert_eq!(
        said(&page, "tk-group-title"),
        ["Today", "On the Way", "No Delivery Notice", "Delivered"]
    );
    assert_eq!(said(&page, "pk-name").len(), 5);
    assert_eq!(page.summary.label(), "1 today · 2 on the way");
    show(&page, &[]);
    assert_eq!(page.stack.visible_child_name().as_deref(), Some("status"));
    assert_eq!(page.summary.label(), "");
    window.destroy();
}

/// Where a parcel is moves under its name as the window narrows, and is on
/// screen once at every width.
fn where_it_is_shows_once_at_any_width() {
    for (width, track, below) in [(1000, true, false), (620, false, false), (400, false, true)] {
        let (window, page, _) = page(width);
        let seen = |class: &str| {
            descendants(&page.page)
                .iter()
                .any(|w| w.has_css_class(class) && w.is_mapped())
        };
        assert_eq!(seen("pk-track"), track, "the track at {width}");
        assert_eq!(seen("below"), below, "the line under the name at {width}");
        assert_eq!(seen("pk-place"), !below, "the last column at {width}");
        for id in 1..=5 {
            page.set_open(Some(id));
            spin(Duration::from_millis(250));
            let (least, ..) = page.page.measure(gtk::Orientation::Horizontal, -1);
            assert!(least <= 360, "parcel {id} needs {least} pixels");
        }
        window.destroy();
    }
}

/// The carrier's logo leads the line from the moment it is there. Its
/// initials stand in until then, and the sign of a parcel where nobody said
/// who brings it.
fn a_logo_takes_the_place_of_the_initials() {
    let there = Rc::new(Cell::new(false));
    let has = Rc::clone(&there);
    let logo = move |domain: &str| {
        let white = gtk::glib::Bytes::from_owned(vec![255u8; 128 * 128 * 4]);
        let format = gtk::gdk::MemoryFormat::R8g8b8a8;
        (has.get() && domain == "ups.com")
            .then(|| gtk::gdk::MemoryTexture::new(128, 128, format, &white, 128 * 4).upcast())
    };
    let page = Packages::build(
        Weak::new(),
        Hooks {
            logo: Box::new(logo),
            ..hooks(&Asked::default())
        },
    );
    let mut parcels = parcels();
    parcels[1].0.parcel.carrier = Some(Carrier::Other("Swift Courier".into()));
    parcels[2].0.parcel.carrier = None;
    // Wider than the square, which keeps its size all the same.
    parcels[3].0.parcel.carrier = Some(Carrier::Other("WWWW Express".into()));
    parcels[4].0.parcel.carrier = Some(Carrier::RoyalMail);
    show(&page, &parcels);
    let window = adw::Window::builder()
        .default_width(1000)
        .default_height(850)
        .content(&page.page)
        .build();
    window.present();
    spin(Duration::from_millis(400));

    // What is in the square, and how large the square and its line are.
    let tile = |id: i64| {
        let state = page.state.borrow();
        let (root, line) = (&state.rows[&id].tile.root, &state.rows[&id].line);
        assert_eq!((root.width(), root.height()), (36, 36), "parcel {id}");
        let inside = root.child().expect("something in the square");
        let said = match inside.downcast::<gtk::Image>() {
            Ok(_) if state.rows[&id].tile.has_logo() => "logo".to_string(),
            Ok(image) => image.icon_name().expect("a sign").to_string(),
            Err(label) => label.downcast::<gtk::Label>().unwrap().label().to_string(),
        };
        (said, line.height())
    };
    let before: Vec<_> = (1..=5).map(tile).collect();
    let said: Vec<_> = before.iter().map(|(said, _)| said.as_str()).collect();
    assert_eq!(said, ["UPS", "SC", ICON, "WWWW", "RM"]);

    there.set(true);
    page.draw_logos(|domain| domain == "royalmail.com");
    spin(Duration::from_millis(50));
    assert_eq!(tile(1), before[0], "nobody said that this one came");
    page.draw_logos(|domain| domain == "ups.com");
    spin(Duration::from_millis(50));
    for (id, (said, height)) in (1..).zip(&before) {
        let now = if said == "UPS" { "logo" } else { said };
        assert_eq!(tile(id), (now.to_string(), *height), "parcel {id}");
    }
    // Coming back to the page asks only for what is missing, so a logo the
    // app no longer has at hand stays. Turning logos off takes it away.
    there.set(false);
    page.shown();
    spin(Duration::from_millis(50));
    assert_eq!(tile(1).0, "logo");
    page.draw_logos(|_| true);
    spin(Duration::from_millis(50));
    assert_eq!((1..=5).map(tile).collect::<Vec<_>>(), before);
    there.set(true);
    page.shown();
    spin(Duration::from_millis(50));
    assert_eq!(tile(1).0, "logo", "one more try");
    window.destroy();
}

/// A colour alone says nothing to someone who cannot tell it from the
/// others, so news that stands out has a sign before its words as well.
fn news_that_stands_out_has_a_sign() {
    let mut parcels = parcels();
    parcels[2].0.parcel.trouble = Some(Trouble::Delayed);
    for width in [1000, 400] {
        let (window, page, _) = page(width);
        show(&page, &parcels);
        spin(Duration::from_millis(100));
        let state = page.state.borrow();
        let sign = |id: i64| {
            let signs: Vec<_> = descendants(state.rows[&id].line.upcast_ref())
                .into_iter()
                .filter(|w| w.is_mapped())
                .filter(|w| w.parent().is_some_and(|p| p.has_css_class("pk-status")))
                .filter_map(|w| w.downcast::<gtk::Image>().ok()?.icon_name())
                .collect();
            assert!(signs.len() < 2, "once at {width}: {signs:?}");
            signs.first().map(|sign| sign.to_string())
        };
        assert_eq!(sign(1).as_deref(), Some(ICON), "it comes today");
        assert_eq!(sign(2), None);
        assert_eq!(sign(3).as_deref(), Some("dialog-warning-symbolic"));
        assert_eq!(sign(4), None);
        assert_eq!(sign(5).as_deref(), Some("penguin-mail-ct-ok-symbolic"));
        drop(state);
        window.destroy();
    }
}

fn a_line_opens_its_details_and_closes_the_others() {
    let (window, page, asked) = page(1000);
    line(&page, 2).emit_clicked();
    assert_eq!(open(&page), [2]);
    line(&page, 1).emit_clicked();
    assert_eq!(open(&page), [1]);
    let row = page.state.borrow().rows[&1].root.clone();
    press(row.upcast_ref(), "Open Mail");
    assert_eq!(*asked.borrow(), ["mail 1 t1"]);
    line(&page, 1).emit_clicked();
    assert!(open(&page).is_empty());
    assert!(!page.close(true), "Escape is free when nothing is open");
    window.destroy();
}

fn escape_gives_the_row_the_keyboard_back() {
    let (window, page, _) = page(1000);
    page.set_open(Some(2));
    spin(Duration::from_millis(300));
    let row = page.state.borrow().rows[&2].root.clone();
    let copy = descendants(row.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("pk-copy"))
        .expect("a button that copies the number");
    assert!(copy.grab_focus());
    assert_eq!(page.focused(), Some(2));
    assert!(page.close(true));
    assert_eq!(page.focused(), Some(2));
    assert!(line(&page, 2).has_focus());
    window.destroy();
}

/// News of one parcel redraws the page under the person's hands, so the
/// open details and the keyboard stay where they were.
fn news_leaves_the_open_parcel_and_the_keyboard_alone() {
    let (window, page, _) = page(1000);
    line(&page, 3).grab_focus();
    page.set_open(Some(3));
    let same = page.list.first_child();
    show(&page, &parcels());
    assert_eq!(page.list.first_child(), same, "nothing changed");

    let mut news = parcels();
    news[1] = parcel(2, "Wool socks", Step::Delivered, 0, None);
    show(&page, &news);
    assert_ne!(page.list.first_child(), same);
    assert_eq!(open(&page), [3]);
    assert!(line(&page, 3).has_focus());

    // Marked as delivered, it moves; removed, it leaves the keyboard to
    // the parcel after it.
    news.remove(2);
    show(&page, &news);
    assert!(open(&page).is_empty());
    assert_eq!(page.focused(), Some(4));
    window.destroy();
}

fn a_group_nobody_reported_can_be_settled_at_once() {
    let (window, page, _) = page(1000);
    let all = descendants(&page.page)
        .into_iter()
        .filter(|w| w.has_css_class("tk-link"))
        .count();
    assert_eq!(all, 1, "over No Delivery Notice alone");
    window.destroy();
}

/// Over a parcel that USPS brought without a word stands what the person
/// can do about it, and over nobody else's.
fn a_carrier_that_could_tell_offers_to() {
    for width in [1000, 620, 400] {
        let (window, page, _) = page(width);
        assert!(said(&page, "pk-offer-title").is_empty(), "UPS has no steps");
        let mut usps = parcels();
        usps[3].0.parcel.carrier = Some(Carrier::Usps);
        show(&page, &usps);
        assert_eq!(
            said(&page, "pk-offer-title"),
            ["USPS can tell you when a package is delivered"]
        );
        // Right over the parcel it is about, under its heading.
        let state = page.state.borrow();
        let bar = &state.bar.as_ref().expect("the offer").root;
        let list = state.rows[&4].root.parent();
        assert_eq!(bar.next_sibling(), list, "at {width}");
        let connect: Vec<_> = descendants(bar.upcast_ref())
            .into_iter()
            .filter(|w| w.has_css_class("pk-act") && w.is_mapped())
            .collect();
        assert_eq!(connect.len(), 1, "one button at {width}");
        assert_eq!(state.tiles().count(), 6, "its logo comes like the others");
        drop(state);
        let (least, ..) = page.page.measure(gtk::Orientation::Horizontal, -1);
        assert!(least <= 360, "needs {least} pixels");

        show(&page, &parcels());
        assert!(said(&page, "pk-offer-title").is_empty(), "nothing to offer");
        assert!(page.state.borrow().bar.is_none());
        window.destroy();
    }
}

thread_local! {
    /// Whether the browser of these checks opens.
    static OPENS: Cell<bool> = const { Cell::new(true) };
}

/// The steps name the address the carrier writes to, and end in Done, but
/// not before its page was open, and not once its mails come.
fn the_steps_say_how_things_stand() {
    let today = Local::now().date_naive();
    let shown = |coming, address: Option<&str>| {
        let standing = Standing {
            coming,
            address: address.map(str::to_string),
        };
        // No check starts a browser.
        let opener: connect::Opener = |page, _, then| {
            assert!(page.starts_with("https://"), "{page}");
            then(OPENS.get());
        };
        let steps = connect::dialog(&Carrier::Usps, &standing, today, opener).expect("the steps");
        let window = adw::Window::builder()
            .default_width(700)
            .default_height(700)
            .content(&gtk::Box::new(gtk::Orientation::Vertical, 0))
            .build();
        window.present();
        steps.dialog.present(Some(&window));
        spin(Duration::from_millis(400));
        let labels: Vec<String> = descendants(steps.dialog.upcast_ref())
            .into_iter()
            .filter(|w| w.is_mapped())
            .filter_map(|w| Some(w.downcast::<gtk::Label>().ok()?.text().to_string()))
            .collect();
        (window, steps, labels.join("\n"))
    };
    let (window, steps, words) = shown(Coming::Off, Some("dana@example.com"));
    assert!(words.contains("USPS already writes to dana@example.com,"));
    assert!(words.contains("Check that the email address there is one"));
    assert!(words.contains("tick Email beside Delivery Activity."));
    let open = steps.dialog.focus().expect("a button with the focus");
    assert!(open.has_css_class("yes"), "Return opens the page");
    assert!(steps.done.is_mapped());
    assert!(!steps.done.is_sensitive(), "nobody saw the page yet");
    let missed = |steps: &connect::Dialog| {
        let labels = descendants(steps.dialog.upcast_ref()).into_iter();
        let mut labels = labels.filter_map(|w| w.downcast::<gtk::Label>().ok());
        labels.any(|l| l.is_mapped() && l.text().starts_with("Your browser did not open."))
    };
    // Without a browser the person gets the address to go to.
    let open = open.downcast::<gtk::Button>().unwrap();
    OPENS.set(false);
    open.emit_clicked();
    spin(Duration::from_millis(100));
    assert!(missed(&steps) && steps.done.is_sensitive());
    assert!(!steps.done.has_css_class("suggested-action"));
    OPENS.set(true);
    open.emit_clicked();
    spin(Duration::from_millis(100));
    assert!(!missed(&steps) && steps.done.has_focus());
    assert!(steps.done.has_css_class("suggested-action"));
    window.destroy();

    let (window, _, words) = shown(Coming::Missing(2), None);
    assert!(!words.contains("already writes to"), "{words}");
    assert!(words.contains("No delivery mail came for 2 packages."));
    window.destroy();

    let (window, steps, words) = shown(Coming::On(now()), None);
    assert!(words.contains("Connected."), "{words}");
    assert!(!steps.done.is_visible(), "nothing left to do");
    window.destroy();
}

/// A notification that opens a parcel further down brings it into view.
fn a_row_with_the_keyboard_is_scrolled_to() {
    let (window, page, _) = page(1000);
    let many: Vec<_> = (1..=30)
        .map(|id| parcel(id, "Wool socks", Step::Shipped, 1, Some(2)))
        .collect();
    show(&page, &many);
    let last = page.state.borrow().cards.last().expect("a card").id;
    line(&page, last).grab_focus();
    spin_until("the last row is on screen", || {
        let line = line(&page, last);
        line.compute_point(&page.page, &gtk::graphene::Point::zero())
            .is_some_and(|at| at.y() < page.page.height() as f32)
    });
    window.destroy();
}

pub(crate) fn run() {
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("../../../data/style.css"));
    let display = gtk::gdk::Display::default().expect("a display");
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    crate::ui::composer::fixes::each(&[
        ("the groups come in order", the_groups_come_in_order),
        (
            "where it is shows once at any width",
            where_it_is_shows_once_at_any_width,
        ),
        (
            "a logo takes the place of the initials",
            a_logo_takes_the_place_of_the_initials,
        ),
        (
            "news that stands out has a sign",
            news_that_stands_out_has_a_sign,
        ),
        (
            "a line opens its details and closes the others",
            a_line_opens_its_details_and_closes_the_others,
        ),
        (
            "Escape gives the row the keyboard back",
            escape_gives_the_row_the_keyboard_back,
        ),
        (
            "news leaves the open parcel and the keyboard alone",
            news_leaves_the_open_parcel_and_the_keyboard_alone,
        ),
        (
            "a group nobody reported can be settled at once",
            a_group_nobody_reported_can_be_settled_at_once,
        ),
        (
            "a carrier that could tell offers to",
            a_carrier_that_could_tell_offers_to,
        ),
        (
            "the steps say how things stand",
            the_steps_say_how_things_stand,
        ),
        (
            "a row with the keyboard is scrolled to",
            a_row_with_the_keyboard_is_scrolled_to,
        ),
    ]);
    gtk::style_context_remove_provider_for_display(&display, &css);
}
