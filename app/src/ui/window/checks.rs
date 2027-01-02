//! Checks on a real main window over a throwaway demo store, run from the
//! one GTK test (`composer::richbuffer`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::gdk;
use mailrs_client::open_thread::OpenThread;
use mailrs_client::settings::{Change, Space};
use mailrs_domain::{Target, ThreadSummary};

use super::{MainWindow, Reveal};
use crate::ui::calendar::{draft::Draft, editor};
use crate::ui::composer::fixes;
use crate::ui::conversation::ConversationView;
use crate::ui::packages::checks as packages;

pub(super) async fn wait_for(mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if done() {
            return true;
        }
        gtk::glib::timeout_future(Duration::from_millis(50)).await;
    }
    done()
}

fn opened(thread: &str) -> OpenThread {
    OpenThread::new(
        &Target::thread(1, thread),
        "Subject".to_string(),
        Vec::new(),
        HashMap::new(),
        Vec::new(),
    )
}

pub(crate) async fn run() {
    let app = crate::app::checks::app();
    app.reload_accounts().await.expect("the demo accounts load");
    let win = MainWindow::new(&app);
    win.window.present();
    gtk::glib::timeout_future(Duration::from_millis(300)).await;

    the_bars_over_the_columns_are_one_height(&win);
    super::scroll_edge::checks::run().await;
    letters_leave_a_dialog_alone(&win).await;
    a_click_on_mail_brings_the_mail_space_up(&win).await;
    a_thread_no_row_holds_still_opens(&win).await;
    a_page_hides_the_mail_until_something_asks_for_it(&win).await;
    leaving_the_queue_keeps_what_was_opened_since(&win);
    going_back_drops_the_conversation_on_its_way(&win);
    the_first_screen_copies_the_keyring_command(&win).await;
    a_question_comes_up_over_the_window_of_its_view(&win);
    super::followup::checks::run(&win).await;
    win.window.destroy();
    leaving_asks_about_an_open_event(&app).await;
    let win = app.show_window();
    a_carriers_logo_comes_to_its_packages_and_goes(&app, &win);
    super::waiting_checks::run(&app, &win).await;
    win.window.destroy();
}

/// The bars over the mailboxes, the list and the message end on one line.
fn the_bars_over_the_columns_are_one_height(win: &std::rc::Rc<MainWindow>) {
    let display = gdk::Display::default().expect("a display");
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("../../../data/style.css"));
    let priority = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
    gtk::style_context_add_provider_for_display(&display, &css, priority);
    fn bar(page: Option<gtk::Widget>, class: &str) -> i32 {
        let mut found = page.into_iter().collect::<Vec<_>>();
        while let Some(widget) = found.pop() {
            if widget.has_css_class(class) || widget.css_name() == class {
                return widget.measure(gtk::Orientation::Vertical, -1).0;
            }
            found.extend(widget.last_child());
            found.extend(widget.prev_sibling());
        }
        panic!("no {class} over the column");
    }
    let (list, message) = (win.list.page.child(), win.conversation.page.child());
    let mailboxes = win.sidebar.page.clone().upcast();
    assert_eq!(bar(list, "headerbar"), bar(message.clone(), "headerbar"));
    assert_eq!(bar(Some(mailboxes), "top-bar"), bar(message, "top-bar"));
    gtk::style_context_remove_provider_for_display(&display, &css);
}

/// An event being written in a window of its own is asked about before the
/// app quits or the main window closes. Keep Editing leaves both open, and
/// Discard takes the event's window along.
async fn leaving_asks_about_an_open_event(app: &std::rc::Rc<crate::app::App>) {
    let win = app.show_window();
    let calendar = mailrs_domain::calendar::Calendar {
        id: "primary".into(),
        ..Default::default()
    };
    let mut draft = Draft::new(1, &calendar, 0, 3_600_000, chrono_tz::UTC);
    draft.title = "Fern swap".into();
    win.calendar.edit(draft);
    let event = editor::unsaved().pop().expect("the event is not saved yet");
    assert!(win.unfinished(), "an update must wait for the event");
    let both_open = || win.window.is_visible() && event.is_visible();
    let ways: [(&str, &dyn Fn()); 2] = [
        ("a quit", &|| app.quit()),
        ("closing the window", &|| win.window.close()),
    ];
    for (way, leave) in ways {
        leave();
        let asked = wait_for(|| event.visible_dialog().is_some()).await;
        assert!(asked && both_open(), "{way} asks about the event first");
        let question = event.visible_dialog().expect("the question is up");
        question.close();
        assert!(wait_for(|| event.visible_dialog().is_none()).await);
        gtk::glib::timeout_future(Duration::from_millis(200)).await;
        assert!(both_open(), "Keep Editing after {way} leaves both open");
    }
    win.window.close();
    assert!(wait_for(|| event.visible_dialog().is_some()).await);
    let question = event.visible_dialog().expect("the question again");
    fixes::press(question.upcast_ref(), "Discard");
    assert!(
        wait_for(|| !win.window.is_visible()).await,
        "Discard lets the window close"
    );
    assert!(!editor::any_open(), "the event's window goes with it");
}

/// A letter key pressed over a dialog does nothing to the mail behind it,
/// and the update waits for the dialog.
async fn letters_leave_a_dialog_alone(win: &std::rc::Rc<MainWindow>) {
    let none = gdk::ModifierType::empty();
    assert!(!win.unfinished(), "nothing is open yet");
    assert_eq!(
        win.letter_pressed(gdk::Key::BackSpace, none),
        gtk::glib::Propagation::Stop,
        "the key acts on the mail with no dialog up"
    );
    let dialog = adw::AlertDialog::new(Some("A question"), None);
    dialog.add_response("ok", "OK");
    dialog.present(Some(&win.window));
    assert!(wait_for(|| win.window.visible_dialog().is_some()).await);
    assert_eq!(
        win.letter_pressed(gdk::Key::BackSpace, none),
        gtk::glib::Propagation::Proceed,
        "Backspace reached the mail behind a dialog"
    );
    assert!(win.unfinished(), "an update must wait for the dialog");
    dialog.force_close();
    assert!(wait_for(|| win.window.visible_dialog().is_none()).await);
    assert!(!win.unfinished());
}

/// A notification's click shows the mail, wherever the window was.
async fn a_click_on_mail_brings_the_mail_space_up(win: &std::rc::Rc<MainWindow>) {
    win.show_space(Space::Calendar);
    assert_eq!(win.space(), Space::Calendar, "the calendar is on screen");
    win.reveal(1, "missing".to_string(), Reveal::Read);
    assert_eq!(win.space(), Space::Mail);
}

/// A thread the list holds no row for, as when the chosen category hides
/// it, opens all the same.
async fn a_thread_no_row_holds_still_opens(win: &std::rc::Rc<MainWindow>) {
    let target = Target::thread(1, "no-such-row");
    // Through `reveal`, as a click goes: it takes the place of the check
    // before's thread, which may still wait for the list and would open last.
    win.reveal(1, "no-such-row".to_string(), Reveal::Read);
    let on_its_way = wait_for(|| {
        win.conversation.loading_target().as_ref() == Some(&target)
            || win.conversation.is_showing(&target)
    })
    .await;
    assert!(
        on_its_way,
        "the click did not open its thread; loading {:?}, showing {:?}",
        win.conversation.loading_target(),
        win.conversation.read(|open| open.target())
    );
}

/// Packages takes the place of the list and the conversation. No key of
/// theirs reaches them there, and a search, a thread and the inbox bring
/// them back.
async fn a_page_hides_the_mail_until_something_asks_for_it(win: &std::rc::Rc<MainWindow>) {
    let none = gdk::ModifierType::empty();
    let child = || win.spaces.visible_child_name().map(String::from);
    let packages = || child().as_deref() == Some("packages");
    let mail = || child().as_deref() == Some("mail") && !win.on_page();
    win.conversation.show(opened("b"), false);
    win.show_parcel(None);
    assert!(wait_for(packages).await, "{:?} is on screen", child());
    assert!(win.on_page());
    assert_eq!(win.space(), Space::Mail, "it is one of the mailboxes");
    assert!(
        win.conversation.read(|_| ()).is_none(),
        "a conversation nobody sees stays open"
    );
    for key in [gdk::Key::e, gdk::Key::BackSpace, gdk::Key::r] {
        assert_eq!(
            win.letter_pressed(key, none),
            gtk::glib::Propagation::Proceed,
            "{key:?} went to mail the page hides"
        );
    }
    win.show_space(Space::Calendar);
    win.show_space(Space::Mail);
    assert!(packages(), "the switch goes back to the page");

    win.open_search();
    assert!(wait_for(mail).await, "a search needs the list");
    win.list.search_entry.set_text("lease");
    assert!(win.list.search_open());
    win.show_parcel(None);
    assert!(wait_for(packages).await);
    assert!(!win.list.search_open(), "the search stays behind");
    gtk::glib::timeout_future(Duration::from_millis(600)).await;
    assert!(packages(), "what was typed still ran a search");
    win.reveal(1, "no-such-row".to_string(), Reveal::Read);
    assert!(wait_for(mail).await, "a thread needs the conversation");
    win.conversation.leave();
}

/// A logo that arrives reaches the packages of its carrier, and turning
/// company logos off in Preferences takes it away again.
fn a_carriers_logo_comes_to_its_packages_and_goes(
    app: &std::rc::Rc<crate::app::App>,
    win: &std::rc::Rc<MainWindow>,
) {
    let png = include_bytes!("../../../data/logos/senders/github.png");
    let company_logos = app.company_logos();
    company_logos.set_online(false);
    // The demo has them off. Nothing below lets one be looked for.
    company_logos.set_enabled(true);
    packages::fill(&win.packages);
    assert_eq!(packages::logos(&win.packages), [false; 5]);
    company_logos.arrive("fedex.com", png.to_vec());
    assert_eq!(packages::logos(&win.packages), [false; 5], "not theirs");
    company_logos.arrive("ups.com", png.to_vec());
    assert_eq!(packages::logos(&win.packages), [true; 5]);
    app.change_settings(Change::CompanyLogos(false));
    assert_eq!(packages::logos(&win.packages), [false; 5]);
    app.change_settings(Change::CompanyLogos(true));
}

/// The queue ending for a message the reader left does not close the one
/// they moved to.
fn leaving_the_queue_keeps_what_was_opened_since(win: &std::rc::Rc<MainWindow>) {
    win.conversation.show(opened("b"), false);
    let asked = Some(Target::thread(1, "a"));
    win.left_queue(&win.conversation, &asked);
    assert!(
        win.conversation.is_showing(&Target::thread(1, "b")),
        "the message being read closed"
    );
    win.left_queue(&win.conversation, &Some(Target::thread(1, "b")));
    assert!(
        win.conversation.read(|_| ()).is_none(),
        "its own message stays"
    );
}

/// The keyring notice of the first screen has a button that works.
async fn the_first_screen_copies_the_keyring_command(win: &std::rc::Rc<MainWindow>) {
    win.keyring_banner.emit_by_name::<()>("button-clicked", &[]);
    let copied = win.window.clipboard().read_text_future().await;
    assert_eq!(
        copied.ok().flatten().as_deref(),
        Some(mailrs_client::keyring_plug::COMMAND)
    );
}

/// Down and Up again before the next conversation loaded: Archive must reach
/// the one on screen.
fn going_back_drops_the_conversation_on_its_way(win: &std::rc::Rc<MainWindow>) {
    win.conversation.show(opened("a"), false);
    let ticket = win.conversation.start_loading();
    win.conversation.loading_thread(Target::thread(1, "b"));
    win.open_thread(ThreadSummary {
        account_id: 1,
        id: "a".into(),
        ..ThreadSummary::default()
    });
    assert_eq!(win.conversation.loading_target(), None);
    assert!(!win.conversation.still_loading(ticket), "b still comes up");
    win.conversation.leave();
}

/// A question about a conversation in a window of its own comes up over
/// that window.
fn a_question_comes_up_over_the_window_of_its_view(win: &std::rc::Rc<MainWindow>) {
    let view = ConversationView::new(|_| {});
    let apart = gtk::Window::builder().child(&view.page).build();
    apart.present();
    assert_eq!(win.parent_of(&view), apart);
    assert_eq!(
        win.parent_of(&win.conversation),
        win.window.clone().upcast::<gtk::Window>()
    );
    apart.destroy();
}
