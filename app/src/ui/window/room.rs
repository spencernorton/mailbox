//! How the window shares its width between the mailboxes, the space on
//! screen (the mail's list and conversation, or the calendar) and the
//! assistant's panel.
//!
//! libadwaita's split views give each pane its own width and clip what
//! does not fit, so a panel beside a space that cannot shrink any further
//! runs off the window's right edge. [`arrange`] decides from the widths
//! each part needs, in pixels, so that whatever sits side by side fits:
//! the panel goes beside the space while both fit, the mailboxes fold
//! away first to make that room, and below that the panel slides over
//! the space instead of squeezing it. Last, the mail's list and
//! conversation stack and show one at a time. [`Room`] holds the
//! window's panes and arranges them each time GTK hands it a width.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

/// The narrowest width each part can take, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Needs {
    /// The mailboxes, or the calendar's own sidebar.
    pub mailboxes: i32,
    /// The space on screen, without the window's buttons: the mail's list
    /// beside its conversation, the calendar, Contacts or Tasks.
    pub space: i32,
    /// The mail's list beside its conversation alone. Below this and the
    /// window's buttons, the two stack and show one at a time.
    pub columns: i32,
    /// The window's own buttons (minimize, maximize, close), which sit
    /// at the end of the space's header unless the panel beside it takes
    /// them into its own.
    pub controls: i32,
    /// The assistant's panel.
    pub panel: i32,
    /// The person chose the full-width list: the list and the open
    /// conversation stack at any width.
    pub list_alone: bool,
}

/// What the window folds away or lays over the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrangement {
    /// The mailboxes leave the side of the space and wait behind the
    /// list's sidebar button.
    pub mailboxes_fold: bool,
    /// The panel, open or not, slides over the space rather than sitting
    /// beside it.
    pub panel_overlays: bool,
    /// The panel's width.
    pub panel_width: i32,
    /// The mail's list and conversation stack and show one at a time,
    /// with a back button, rather than sitting side by side.
    pub columns_fold: bool,
}

/// The panel's narrowest width, where its suggestions still read well
/// and its entry and Send button fit.
pub const PANEL_LEAST: i32 = 320;

/// The share of the window the panel takes while that fits.
const PANEL_SHARE: f64 = 0.3;
/// The panel grows no wider than this, however wide the window.
const PANEL_WIDEST: i32 = 460;

/// Fits preferred `pref_mailboxes` and `pref_messages` widths into `available`
/// pixels by trimming proportionally from each column's surplus above its
/// minimum before the window ever folds the sidebar away.
pub fn fit_columns(
    available: i32,
    pref_mailboxes: i32,
    min_mailboxes: i32,
    pref_messages: i32,
    min_messages: i32,
) -> (i32, i32) {
    let min_mb = min_mailboxes.min(pref_mailboxes);
    let min_msg = min_messages.min(pref_messages);
    let pref_sum = pref_mailboxes.saturating_add(pref_messages);
    if pref_sum <= available {
        return (pref_mailboxes, pref_messages);
    }
    let min_sum = min_mb.saturating_add(min_msg);
    if available <= min_sum {
        return (min_mb, min_msg);
    }
    let overshoot = pref_sum - available;
    let s_mb = pref_mailboxes - min_mb;
    let s_msg = pref_messages - min_msg;
    let surplus = s_mb + s_msg;
    if surplus <= 0 {
        return (min_mb, min_msg);
    }
    let trim_mb = ((i64::from(overshoot) * i64::from(s_mb)) / i64::from(surplus)) as i32;
    let trim_mb = trim_mb.clamp(0, s_mb);
    let trim_msg = (overshoot - trim_mb).clamp(0, s_msg);
    let trim_mb = (overshoot - trim_msg).clamp(0, s_mb);
    (pref_mailboxes - trim_mb, pref_messages - trim_msg)
}

/// Fits a single preferred column width into `available` pixels down to `min`.
pub fn fit_single(available: i32, pref: i32, min: i32) -> i32 {
    let floor = min.min(pref);
    pref.min(available).max(floor)
}

/// Arranges a window `width` pixels wide. A closed panel lies over the
/// space, whatever the width: libadwaita gives even a closed panel a pane
/// of what the content leaves beside it, and a pane the content leaves too
/// little (the mailboxes still in view, or a mail or calendar that has not
/// measured its buttons yet) is squeezed below the panel's own minimum.
/// Over the space it keeps its width. Opening decides again at once.
pub fn arrange(width: i32, panel_open: bool, needs: Needs) -> Arrangement {
    let arranged = fit(width, panel_open, needs);
    Arrangement {
        columns_fold: arranged.columns_fold || needs.list_alone,
        ..arranged
    }
}

fn fit(width: i32, panel_open: bool, needs: Needs) -> Arrangement {
    let share = (f64::from(width) * PANEL_SHARE) as i32;
    let panel_natural = share.clamp(needs.panel, PANEL_WIDEST.max(needs.panel));
    let with_mailboxes = needs.mailboxes + needs.space;
    // Without the panel beside it, the space's own header holds the
    // window's buttons.
    let mailboxes_fit_alone = width >= with_mailboxes + needs.controls;
    if width - needs.panel >= with_mailboxes {
        Arrangement {
            mailboxes_fold: !panel_open && !mailboxes_fit_alone,
            panel_overlays: !panel_open,
            panel_width: panel_natural.min(width - with_mailboxes),
            columns_fold: false,
        }
    } else if width - needs.panel >= needs.space {
        // The mailboxes stay while the panel is closed and fold only
        // when it opens and needs their room.
        Arrangement {
            mailboxes_fold: panel_open || !mailboxes_fit_alone,
            panel_overlays: !panel_open,
            panel_width: panel_natural.min(width - needs.space),
            columns_fold: false,
        }
    } else {
        // With the mailboxes gone, a window still too narrow for the list
        // beside the conversation and its header shows one at a time.
        Arrangement {
            mailboxes_fold: !mailboxes_fit_alone,
            panel_overlays: true,
            panel_width: panel_natural.min(width),
            columns_fold: width < needs.columns + needs.controls,
        }
    }
}

/// A window arrangement together with any fitted preferred widths for the
/// mailbox sidebar and message list columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub arranged: Arrangement,
    pub mailboxes_width: Option<i32>,
    pub messages_width: Option<i32>,
}

type Decide = Box<dyn Fn(i32) -> Plan>;
type Apply = Box<dyn Fn(Plan)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Room {
        pub(super) child: RefCell<Option<gtk::Widget>>,
        pub(super) decide: RefCell<Option<Decide>>,
        pub(super) apply: RefCell<Option<Apply>>,
        /// The width GTK last handed over.
        pub(super) width: Cell<i32>,
        /// What the last decision was, applied or waiting to be.
        pub(super) planned: Cell<Option<Plan>>,
        /// What the panes show now.
        pub(super) applied: Cell<Option<Plan>>,
        pub(super) queued: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Room {
        const NAME: &'static str = "MailrsWindowRoom";
        type Type = super::Room;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Room {
        fn constructed(&self) {
            self.parent_constructed();
            // A new arrangement lands on the next idle, so for one frame
            // the panes can be wider than the window.
            self.obj().set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            if let Some(child) = self.child.take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Room {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.child.borrow().clone() else {
                return (0, 0, -1, -1);
            };
            let measured = child.measure(orientation, for_size);
            match orientation {
                // The width the panes ask for follows the arrangement,
                // which follows the width: asking for it would let the
                // window grow each time the panel widens. The room takes
                // any width and arranges the panes to fit.
                gtk::Orientation::Horizontal => (0, measured.1, -1, -1),
                _ => measured,
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            self.width.set(width);
            self.decide(true);
            let (min, _, _, _) = child.measure(gtk::Orientation::Horizontal, height);
            child.allocate(width.max(min), height, baseline, None);
        }
    }

    impl Room {
        /// Decides again for the last width. A change goes on screen now
        /// when `now`, which only a pass about to hand out space may ask
        /// for: libadwaita gives a pane what the content leaves it, so a
        /// pass that runs on the old state squeezes a pane below its
        /// minimum, and GTK warns each time. Otherwise, and when applying
        /// is already under way, it lands on the next idle.
        pub(super) fn decide(&self, now: bool) {
            let width = self.width.get();
            if width <= 0 {
                return;
            }
            let Some(planned) = self.decide.borrow().as_ref().map(|decide| decide(width)) else {
                return;
            };
            self.planned.set(Some(planned));
            if self.applied.get() == Some(planned) {
                return;
            }
            if now && self.apply_planned() {
                return;
            }
            if self.queued.replace(true) {
                return;
            }
            let room = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                let Some(room) = room.upgrade() else { return };
                room.imp().queued.set(false);
                room.imp().apply_planned();
            });
        }

        /// Puts the last decision on screen, unless an application is
        /// already running; that one's changes ask for a decision of
        /// their own, which waits for the next idle.
        fn apply_planned(&self) -> bool {
            let Some(planned) = self.planned.get() else {
                return true;
            };
            // No borrow may be held across `apply`: it can close the
            // panel, which asks for a decision.
            if self.applied.get() == Some(planned) {
                return true;
            }
            let Some(apply) = self.apply.take() else {
                return false;
            };
            self.applied.set(Some(planned));
            apply(planned);
            self.apply.replace(Some(apply));
            true
        }
    }
}

glib::wrapper! {
    /// Holds the window's panes and arranges them for the width it gets.
    pub struct Room(ObjectSubclass<imp::Room>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Room {
    /// Holds `child`. Each time the width or what the panes need changes,
    /// `decide` works out an arrangement for the width, and `apply` puts
    /// a new one on screen.
    pub fn new(
        child: &impl IsA<gtk::Widget>,
        decide: impl Fn(i32) -> Plan + 'static,
        apply: impl Fn(Plan) + 'static,
    ) -> Room {
        let room: Room = glib::Object::new();
        child.set_parent(&room);
        let imp = room.imp();
        imp.child.replace(Some(child.clone().upcast()));
        imp.decide.replace(Some(Box::new(decide)));
        imp.apply.replace(Some(Box::new(apply)));
        room
    }

    /// Decides again, for a change GTK does not hand a new width for,
    /// such as the panel opening or closing.
    pub fn rearrange(&self) {
        self.imp().decide(true);
    }
}

/// In a demo window with room for only two of the mailboxes, the mail and
/// the assistant: closing the assistant slides the mailboxes back in,
/// opening it before they are in leaves the mail to the pointer, and
/// neither the assistant nor a search in a narrow window leaves the cursor
/// in a pane that is not on screen.
#[cfg(test)]
pub(crate) async fn check_panes() {
    use gtk::graphene::Point;
    use std::rc::Rc;

    let core = mailrs_client::core::Core::open(true).expect("isolated demo core");
    let gio = gtk::gio::Application::builder()
        .application_id("io.github.c9dev.PenguinMail.PanesTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gio.register(gtk::gio::Cancellable::NONE).unwrap();
    let app = crate::app::App::new(&gio, core, true, None, None);
    app.reload_accounts().await.unwrap();
    let win = super::MainWindow::new(&app);
    // At low priority, every frame and arrangement that is due goes first,
    // so a busy machine takes longer and does not fail.
    let wait = |ms| {
        let time = std::time::Duration::from_millis(ms);
        glib::timeout_future_with_priority(glib::Priority::LOW, time)
    };
    let until = async |state: &dyn Fn() -> bool| {
        for _ in 0..1000 {
            if state() {
                break;
            }
            wait(10).await;
        }
    };
    // Waits for `state`, then for what it set moving.
    let settled = async |state: &dyn Fn() -> bool| {
        until(state).await;
        wait(800).await;
    };
    let cursor_on_screen =
        || GtkWindowExt::focus(&win.window).is_some_and(|widget| widget.is_mapped());
    win.window.set_default_size(1200, 800);
    win.window.present();
    settled(&|| win.split.is_pin_sidebar()).await;
    win.toggle_assistant();
    settled(&|| win.split.is_collapsed()).await;
    assert!(win.split.is_collapsed(), "the assistant took the room");
    assert!(cursor_on_screen(), "keys reach the assistant");

    win.toggle_assistant();
    until(&|| !win.split.is_collapsed()).await;
    win.toggle_assistant();
    settled(&|| win.split.is_collapsed()).await;
    let page = &win.list.page;
    let middle = Point::new(page.width() as f32 / 2.0, page.height() as f32 / 2.0);
    let middle = page
        .compute_point(&win.window, &middle)
        .expect("the list is in the window");
    let (x, y) = (f64::from(middle.x()), f64::from(middle.y()));
    let under = win.window.pick(x, y, gtk::PickFlags::DEFAULT);
    assert!(
        under.as_ref().is_some_and(|w| w.is_ancestor(page)),
        "something covers the mail: {under:?}"
    );

    // The panes ask for the mailboxes' width as far as they have slid in,
    // so for none of it the moment they unfold.
    let least = |split: &adw::OverlaySplitView| split.measure(gtk::Orientation::Horizontal, -1).0;
    let unfolding = Rc::new(Cell::new(0));
    let seen = Rc::clone(&unfolding);
    win.split
        .connect_collapsed_notify(move |split| seen.set(least(split)));
    win.toggle_assistant();
    settled(&|| !win.split.is_collapsed()).await;
    assert!(
        unfolding.get() < least(&win.split),
        "the mailboxes jumped in"
    );

    win.window.set_default_size(760, 800);
    settled(&|| win.nav.is_collapsed()).await;
    assert!(win.nav.is_collapsed(), "the conversation covers the list");
    win.nav.set_show_content(true);
    settled(&|| win.nav.shows_content()).await;
    win.open_search();
    settled(&cursor_on_screen).await;
    assert!(cursor_on_screen(), "keys reach the search box");
    win.window.destroy();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the demo's mail measures at the default text size, with a
    /// conversation open.
    const MAIL: Needs = Needs {
        mailboxes: 257,
        space: 767,
        columns: 767,
        controls: 108,
        panel: 320,
        list_alone: false,
    };

    #[test]
    fn the_full_width_list_stacks_at_any_width() {
        let alone = Needs {
            list_alone: true,
            ..MAIL
        };
        for width in [500, 1000, 1600] {
            assert!(arrange(width, false, alone).columns_fold, "at {width}");
        }
        assert!(!arrange(1600, false, MAIL).columns_fold);
    }

    #[test]
    fn a_wide_window_keeps_everything_side_by_side() {
        let arranged = arrange(1600, true, MAIL);
        assert_eq!(
            arranged,
            Arrangement {
                mailboxes_fold: false,
                panel_overlays: false,
                panel_width: 460,
                columns_fold: false,
            }
        );
    }

    #[test]
    fn the_owners_window_folds_the_mailboxes_for_the_open_panel() {
        let arranged = arrange(1330, true, MAIL);
        assert_eq!(
            arranged,
            Arrangement {
                mailboxes_fold: true,
                panel_overlays: false,
                panel_width: 399,
                columns_fold: false,
            }
        );
    }

    #[test]
    fn the_space_needs_room_for_the_window_buttons_while_the_panel_is_closed() {
        assert!(arrange(1100, false, MAIL).mailboxes_fold);
    }

    #[test]
    fn the_mailboxes_stay_while_the_panel_is_closed() {
        assert!(!arrange(1330, false, MAIL).mailboxes_fold);
    }

    #[test]
    fn a_closed_panel_lies_over_the_space_at_every_width() {
        for width in (360..2400).step_by(3) {
            assert!(arrange(width, false, MAIL).panel_overlays, "at {width}");
        }
    }

    #[test]
    fn an_open_panel_sits_beside_the_space_while_both_fit() {
        assert!(!arrange(1330, true, MAIL).panel_overlays);
        assert!(!arrange(1600, true, MAIL).panel_overlays);
        assert!(arrange(1000, true, MAIL).panel_overlays);
    }

    #[test]
    fn the_panel_shrinks_to_its_minimum_before_it_overlays() {
        let arranged = arrange(1100, true, MAIL);
        assert_eq!(
            (arranged.panel_overlays, arranged.panel_width),
            (false, 330)
        );
    }

    #[test]
    fn the_panel_overlays_once_the_space_and_panel_do_not_fit() {
        assert!(arrange(1000, true, MAIL).panel_overlays);
    }

    #[test]
    fn the_mailboxes_fold_when_the_space_alone_does_not_fit_beside_them() {
        assert!(arrange(1000, false, MAIL).mailboxes_fold);
    }

    #[test]
    fn a_window_too_narrow_for_the_list_beside_the_conversation_stacks_them() {
        for width in [874, 800, 700, 620] {
            assert!(arrange(width, false, MAIL).columns_fold, "at {width}");
        }
    }

    #[test]
    fn the_list_stays_beside_the_conversation_while_both_fit() {
        for width in [875, 900, 1100, 1440] {
            assert!(!arrange(width, false, MAIL).columns_fold, "at {width}");
        }
    }

    #[test]
    fn the_calendar_does_not_stack_the_mail() {
        let wide_calendar = Needs {
            space: 1000,
            ..MAIL
        };
        assert!(!arrange(900, false, wide_calendar).columns_fold);
    }

    #[test]
    fn preferred_columns_yield_proportionally_before_folding_sidebar() {
        // Reproduces saved wide columns (353 + 560) inside a 1320 px window
        // once a conversation toolbar (~460 + 108 controls) is open: 752 px
        // remains for both columns, which comfortably fits above 220 + 300.
        let (mb, msg) = fit_columns(752, 353, 220, 560, 300);
        assert_eq!(mb + msg, 752);
        assert!((220..=353).contains(&mb));
        assert!((300..=560).contains(&msg));
        // When the window widens back out, preferred widths restore intact.
        assert_eq!(fit_columns(1000, 353, 220, 560, 300), (353, 560));
        // Below minimums, clamp at minimums.
        assert_eq!(fit_columns(480, 353, 220, 560, 300), (220, 300));
        // Single column fitting (e.g. Calendar sidebar or collapsed-sidebar list).
        assert_eq!(fit_single(400, 560, 300), 400);
        assert_eq!(fit_single(600, 560, 300), 560);
        assert_eq!(fit_single(250, 560, 300), 300);
    }

    #[test]
    fn whatever_sits_side_by_side_fits_the_window() {
        // The list over the conversation, once they stack.
        const STACKED: i32 = 467;
        for width in (360..2400).step_by(7) {
            for open in [false, true] {
                let arranged = arrange(width, open, MAIL);
                let mut used = if arranged.columns_fold {
                    STACKED
                } else {
                    MAIL.space
                };
                if !arranged.mailboxes_fold {
                    used += MAIL.mailboxes;
                }
                if open && !arranged.panel_overlays {
                    assert!(arranged.panel_width >= MAIL.panel, "at {width}");
                    used += arranged.panel_width;
                } else {
                    used += MAIL.controls;
                }
                // A space too wide for the window on its own has nothing
                // left to fold; every other arrangement fits.
                let least = STACKED + MAIL.controls;
                assert!(used <= width.max(least), "at {width}, open {open}");
            }
        }
    }
}
