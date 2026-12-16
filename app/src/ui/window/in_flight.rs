//! Mail actions on their way to the server, as the window shows them.
//!
//! An action changes the store and then waits for the server, which can
//! take a while behind a sync pass or a slow connection. The window does
//! not wait with it. The rows the action takes out of the list leave at
//! once and stay out of every refresh until the action ends, and its
//! toast shows at once with an Undo that reverses that action and no
//! later one. Undo pressed while the action still runs, on the toast or
//! with the keyboard, waits for it. Quick actions of one kind share a
//! toast, "Moved 3 conversations to Trash", whose Undo takes all of them
//! back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{Target, ThreadSummary};
use mailrs_sync::{MailAction, Outcome, Recorded, Undone};

use super::MainWindow;
use super::aftermath::covers;

/// How long an action's toast stays, in seconds.
const TOAST_SECONDS: u32 = 5;

/// One recorded action, from the moment it starts.
pub(super) struct Run {
    state: Cell<State>,
    /// Undo was pressed before the action ended.
    undo_wanted: Cell<bool>,
    /// The conversations or messages it was asked to change, then the
    /// ones it changed once it ends.
    count: Cell<usize>,
    /// The press that started it, which a drop across accounts shares
    /// with its other accounts' actions.
    press: Cell<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    /// On the undo stack, under this record.
    Recorded(Recorded),
    /// Failed, recorded nothing, or undone already.
    Gone,
}

/// What a press of Undo does to one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    /// Reverse this record now.
    Now(Recorded),
    /// The action still runs; it is reversed when it ends.
    Later,
    Nothing,
}

impl Run {
    fn new(count: usize) -> Run {
        Run {
            state: Cell::new(State::Running),
            undo_wanted: Cell::new(false),
            count: Cell::new(count),
            press: Cell::new(0),
        }
    }

    fn running(&self) -> bool {
        self.state.get() == State::Running
    }

    /// The action ended. Answers the record to undo now when Undo was
    /// pressed while it ran.
    fn finish(&self, recorded: Option<Recorded>) -> Option<Recorded> {
        if self.undo_wanted.get() {
            self.state.set(State::Gone);
            return recorded;
        }
        self.state
            .set(recorded.map_or(State::Gone, State::Recorded));
        None
    }

    fn undo(&self) -> Pressed {
        match self.state.get() {
            State::Running => {
                self.undo_wanted.set(true);
                Pressed::Later
            }
            State::Recorded(recorded) => {
                self.state.set(State::Gone);
                Pressed::Now(recorded)
            }
            State::Gone => Pressed::Nothing,
        }
    }
}

/// The toast on screen for one or more actions of one kind.
struct Shown {
    toast: adw::Toast,
    action: MailAction,
    /// The toast's own words, which only the same words join; `None` when
    /// it is worded by count.
    message: Option<String>,
    runs: Rc<RefCell<Vec<Rc<Run>>>>,
}

impl Shown {
    fn count(&self) -> usize {
        self.runs.borrow().iter().map(|run| run.count.get()).sum()
    }

    fn holds(&self, run: &Rc<Run>) -> bool {
        self.runs.borrow().iter().any(|held| Rc::ptr_eq(held, run))
    }
}

/// A running action's rows, held out of the list.
struct Held {
    id: u64,
    targets: Vec<Target>,
    /// A refresh kept one of the rows out.
    withheld: Cell<bool>,
}

#[derive(Default)]
pub(super) struct InFlight {
    next: Cell<u64>,
    leaving: RefCell<Vec<Held>>,
    shown: RefCell<Option<Shown>>,
    /// The newest recorded action, which the keyboard's Undo reaches
    /// while it still runs.
    newest: RefCell<Option<Rc<Run>>>,
    /// The press whose actions are starting, while one press starts
    /// several.
    pressing: Cell<Option<u64>>,
}

/// One action's rows in [`InFlight`]'s list of held rows.
#[derive(Debug, Clone, Copy)]
pub(super) struct Leaving(u64);

impl InFlight {
    /// Holds `targets` out of the list until [`Self::arrived`].
    pub(super) fn leave(&self, targets: &[Target]) -> Leaving {
        let id = self.fresh();
        self.leaving.borrow_mut().push(Held {
            id,
            targets: targets.to_vec(),
            withheld: Cell::new(false),
        });
        Leaving(id)
    }

    /// A number no held rows or press had before.
    fn fresh(&self) -> u64 {
        let id = self.next.get() + 1;
        self.next.set(id);
        id
    }

    /// Runs `start` as one press, whose actions Ctrl+Z takes back
    /// together, as a drop on a smart folder starts one in each account.
    pub(super) fn one_press<T>(&self, start: impl FnOnce() -> T) -> T {
        let was = self.pressing.replace(Some(self.fresh()));
        let started = start();
        self.pressing.set(was);
        started
    }

    /// The action ended, so refreshes list its rows again. Answers whether
    /// a refresh kept one out meanwhile, which the window then reads again
    /// (`MainWindow::perform_from`).
    pub(super) fn arrived(&self, leaving: Leaving) -> bool {
        let mut withheld = false;
        self.leaving.borrow_mut().retain(|held| {
            let ended = held.id == leaving.0;
            withheld |= ended && held.withheld.get();
            !ended
        });
        withheld
    }

    /// Whether a refresh kept out rows of an action still running.
    #[cfg(test)]
    pub(super) fn withheld(&self) -> bool {
        self.leaving.borrow().iter().any(|held| held.withheld.get())
    }

    /// Drops the rows running actions took out.
    pub(super) fn keep_out(&self, rows: Vec<ThreadSummary>) -> Vec<ThreadSummary> {
        let leaving = self.leaving.borrow();
        if leaving.is_empty() {
            return rows;
        }
        rows.into_iter()
            .filter(|row| {
                let mut kept = true;
                for held in leaving.iter() {
                    if held.targets.iter().any(|target| covers(target, row)) {
                        held.withheld.set(true);
                        kept = false;
                    }
                }
                kept
            })
            .collect()
    }

    /// An action the window never announced, such as the assistant's, went
    /// on the undo stack, so the keyboard's Undo reaches the stack's top
    /// rather than the newest announced action.
    pub(super) fn recorded_unannounced(&self) {
        self.newest.replace(None);
    }

    /// The newest action, when it still runs.
    fn newest_running(&self) -> Option<Rc<Run>> {
        self.newest.borrow().clone().filter(|run| run.running())
    }

    /// The actions the toast on screen speaks for, with `run` added, when
    /// `run` joins it.
    fn join(
        &self,
        action: &MailAction,
        message: Option<&str>,
        run: &Rc<Run>,
    ) -> Option<Rc<RefCell<Vec<Rc<Run>>>>> {
        let shown = self.shown.borrow();
        let on_screen = shown.as_ref()?;
        if !joins(
            (&on_screen.action, on_screen.message.as_deref()),
            (action, message),
        ) {
            return None;
        }
        on_screen.runs.borrow_mut().push(Rc::clone(run));
        Some(Rc::clone(&on_screen.runs))
    }

    /// Takes the toast on screen down, if any. The borrow ends first:
    /// dismissing emits `dismissed`, whose handler borrows `shown` again.
    fn take_down(&self) {
        let gone = self.shown.borrow_mut().take();
        if let Some(gone) = gone {
            gone.toast.dismiss();
        }
    }
}

/// Whether an action shares the toast on screen, given each one's action
/// and words: the same action worded by count, or the same words. One drop
/// onto a smart folder moves each account's mail into a different folder
/// under one "Moved to" toast, whose Undo then takes all of it back.
fn joins(on_screen: (&MailAction, Option<&str>), incoming: (&MailAction, Option<&str>)) -> bool {
    match (on_screen.1, incoming.1) {
        (None, None) => on_screen.0 == incoming.0,
        (shown, said) => shown == said,
    }
}

/// The actions the keyboard's Undo takes back while a toast is on screen,
/// given the actions the toast speaks for and the newest action: those of
/// the newest press, as one drop on a smart folder starts in each account.
/// A press before it is left for the next Ctrl+Z, even under one toast.
fn keyboard_undo_runs(runs: &[Rc<Run>], newest: &Rc<Run>) -> Vec<Rc<Run>> {
    match runs.iter().any(|run| Rc::ptr_eq(run, newest)) {
        true => runs
            .iter()
            .filter(|run| run.press.get() == newest.press.get())
            .cloned()
            .collect(),
        false => vec![Rc::clone(newest)],
    }
}

impl MainWindow {
    /// Starts showing a recorded action: its toast at once, or the toast on
    /// screen counting it too, which then starts its time again. `message`
    /// words the toast in place of the count, and such a toast joins only
    /// one with the same words. An action with no words gets no toast, and
    /// the keyboard's Undo still reaches it.
    pub(super) fn announce(
        self: &Rc<Self>,
        action: &MailAction,
        count: usize,
        message: Option<String>,
    ) -> Rc<Run> {
        let run = Rc::new(Run::new(count));
        let press = self.in_flight.pressing.get();
        run.press
            .set(press.unwrap_or_else(|| self.in_flight.fresh()));
        self.in_flight.newest.replace(Some(Rc::clone(&run)));
        let runs = self
            .in_flight
            .join(action, message.as_deref(), &run)
            .unwrap_or_else(|| Rc::new(RefCell::new(vec![Rc::clone(&run)])));
        self.show_toast(action.clone(), message, runs);
        run
    }

    /// Puts up the toast for `runs` in place of the one on screen.
    fn show_toast(
        self: &Rc<Self>,
        action: MailAction,
        message: Option<String>,
        runs: Rc<RefCell<Vec<Rc<Run>>>>,
    ) {
        self.in_flight.take_down();
        let count = runs.borrow().iter().map(|run| run.count.get()).sum();
        let threading = self.settings_with(|s| s.threading);
        let Some(title) = message
            .clone()
            .or_else(|| super::done_message(&action, count, threading))
        else {
            return;
        };
        // High, so the newest action's toast shows now instead of queueing
        // behind the last one.
        let toast = adw::Toast::builder()
            .title(super::toast_title(&title))
            .button_label(gettext("Undo"))
            .timeout(TOAST_SECONDS)
            .priority(adw::ToastPriority::High)
            .build();
        let (weak, undoing) = (Rc::downgrade(self), Rc::clone(&runs));
        toast.connect_button_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.undo_runs(&undoing.borrow());
            }
        });
        let weak = Rc::downgrade(self);
        toast.connect_dismissed(move |gone| {
            let Some(win) = weak.upgrade() else { return };
            let mut shown = win.in_flight.shown.borrow_mut();
            if shown.as_ref().is_some_and(|s| &s.toast == gone) {
                shown.take();
            }
        });
        self.toasts.add_toast(toast.clone());
        self.in_flight.shown.replace(Some(Shown {
            toast,
            action,
            message,
            runs,
        }));
    }

    /// The action behind `run` ended. Its toast counts what it changed,
    /// or goes when the actions it speaks for changed nothing, and the
    /// action is undone now if Undo was pressed while it ran.
    pub(super) fn ran(self: &Rc<Self>, run: &Rc<Run>, outcome: &Outcome) {
        let undo_now = run.finish(outcome.recorded);
        let was = run.count.replace(outcome.done.len());
        let retitle = {
            let shown = self.in_flight.shown.borrow();
            shown
                .as_ref()
                .filter(|s| s.holds(run))
                .map(|s| (s.count(), s.action.clone(), s.message.is_none()))
        };
        match retitle {
            Some((0, ..)) => self.in_flight.take_down(),
            Some((count, action, true)) if count != was => {
                let threading = self.settings_with(|s| s.threading);
                if let (Some(title), Some(shown)) = (
                    super::done_message(&action, count, threading),
                    self.in_flight.shown.borrow().as_ref(),
                ) {
                    shown.toast.set_title(&super::toast_title(&title));
                }
            }
            _ => {}
        }
        if let Some(recorded) = undo_now {
            self.undo_recorded(vec![recorded]);
        }
    }

    /// The keyboard's Undo: the newest action while it still runs, which
    /// waits for it to end, or the top of the undo stack.
    pub(super) fn undo_newest(self: &Rc<Self>) -> bool {
        let Some(run) = self.in_flight.newest_running() else {
            return false;
        };
        run.undo();
        self.say_now(&gettext("Undo will run when this finishes"));
        true
    }

    /// The keyboard's Undo while the toast on screen speaks for several
    /// actions of the newest press: all of them, and the toast goes, so
    /// the next Ctrl+Z reaches the action before them. False when the
    /// newest press started one action, or no toast shows it.
    pub(super) fn undo_shown(self: &Rc<Self>) -> bool {
        let runs = {
            let shown = self.in_flight.shown.borrow();
            let newest = self.in_flight.newest.borrow().clone();
            match (shown.as_ref(), newest) {
                (Some(shown), Some(newest)) => keyboard_undo_runs(&shown.runs.borrow(), &newest),
                _ => Vec::new(),
            }
        };
        // shortcut: once the toast goes (timed out, replaced, or a later press on it taken back), Ctrl+Z goes back to one account per press; group the drop's records in the core undo stack if that matters.
        if runs.len() < 2 {
            return false;
        }
        self.in_flight.take_down();
        self.undo_runs(&runs);
        true
    }

    /// The toast's Undo: each action it speaks for, newest first. One
    /// still running is undone when it ends.
    fn undo_runs(self: &Rc<Self>, runs: &[Rc<Run>]) {
        let pressed: Vec<Pressed> = runs.iter().rev().map(|run| run.undo()).collect();
        let now: Vec<Recorded> = pressed
            .iter()
            .filter_map(|p| match p {
                Pressed::Now(recorded) => Some(*recorded),
                _ => None,
            })
            .collect();
        if !now.is_empty() {
            self.undo_recorded(now);
        } else if pressed.contains(&Pressed::Later) {
            self.say_now(&gettext("Undo will run when this finishes"));
        }
    }

    /// Reverses these actions in order and says how it went: the first
    /// failure, or what the last one took back.
    fn undo_recorded(self: &Rc<Self>, records: Vec<Recorded>) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let mut said: Option<Undone> = None;
            for recorded in records {
                let Some(undone) = this.core.undo_this(recorded).await else {
                    continue;
                };
                this.after_mail(super::aftermath::Cause::Undid, &undone.outcome, None);
                let failed_before = said
                    .as_ref()
                    .is_some_and(|s| s.outcome.first_error().is_some());
                if !failed_before {
                    said = Some(undone);
                }
            }
            this.say_undone(said);
        });
    }

    /// The toast after an undo: what it took back, or why it could not.
    pub(super) fn say_undone(self: &Rc<Self>, undone: Option<Undone>) {
        let Some(undone) = undone else {
            return self.say_now(&gettext("Nothing to undo"));
        };
        match undone.outcome.first_error() {
            Some(error) => self.say_now(error),
            None => self.say_now(&fill(
                &gettext("{action} undone"),
                &[("action", &undone.words)],
            )),
        }
    }

    /// A toast that shows at once, beside the action toasts that do.
    pub(super) fn say_now(&self, text: &str) {
        self.toasts.add_toast(
            adw::Toast::builder()
                .title(super::toast_title(text))
                .timeout(4)
                .priority(adw::ToastPriority::High)
                .build(),
        );
    }
}

/// Ctrl+Z in `win` takes back one press while its toast shows: the last
/// of two moves into one folder, though their toast joined them. An
/// action recorded with no toast after it, as the assistant's, is newer
/// than the press on the toast, which Ctrl+Z then leaves.
#[cfg(test)]
pub(super) fn check_keyboard_undo(win: &Rc<MainWindow>) {
    use mailrs_sync::TriageAction;

    let move_to = MailAction::Triage(TriageAction::MoveTo("Label_1".into()));
    let words = || Some("Moved to Receipts".to_string());
    let first = win.announce(&move_to, 1, words());
    let newest = win.announce(&move_to, 1, words());
    win.undo();
    assert!(
        newest.undo_wanted.get() && !first.undo_wanted.get(),
        "Ctrl+Z takes back the newest move and leaves the one before"
    );

    // A drop across two accounts, as one press under the toast.
    let moved = || win.announce(&move_to, 1, words());
    let across = || win.in_flight.one_press(|| [moved(), moved()]);
    across();
    let unrecorded = Outcome {
        done: Vec::new(),
        failed: Vec::new(),
        recorded: None,
    };
    win.mail_changed(&move_to, &unrecorded);
    assert!(
        win.undo_shown(),
        "a change kept off the undo stack leaves Ctrl+Z on the drop"
    );
    let dropped = across();
    let assistant = Outcome {
        recorded: Some(Recorded::for_tests(9)),
        ..unrecorded
    };
    win.mail_changed(&move_to, &assistant);
    assert!(
        !win.undo_shown() && !win.undo_newest(),
        "Ctrl+Z after the assistant's move goes to the undo stack, not the drop on the toast"
    );
    let read_after = across();
    win.inboxes_read();
    assert!(
        !win.undo_shown() && !win.undo_newest(),
        "Ctrl+Z after the tray's Mark All as Read goes to the undo stack"
    );
    assert!(
        dropped
            .iter()
            .chain(&read_after)
            .all(|run| !run.undo_wanted.get())
    );
}

/// An archive taken in a smart folder over Gmail's Clients label takes its
/// row at once and keeps it out of the refreshes while Gmail waits. Gmail
/// only takes the conversation out of the Inbox, so it is still in Clients,
/// and the end of the archive reads it back into the list.
#[cfg(test)]
pub(super) async fn check_held_rows_list_again(
    win: &Rc<MainWindow>,
    account_id: mailrs_domain::AccountId,
    gmail: &mailrs_sync::fake::FakeGmail,
) {
    use std::time::Duration;

    use mailrs_domain::SmartMailbox;
    use mailrs_sync::{History, TriageAction};

    let listed = || win.list.lists(account_id, "t-invite");
    let wait_for = async |want: bool| {
        for _ in 0..200 {
            if listed() == want {
                return;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
    };
    win.show_mailbox(super::Mailbox::Smart(SmartMailbox {
        id: "clients".into(),
        name: "Clients".into(),
        folder: Some("Clients".into()),
        account: None,
        match_all: true,
        conditions: Vec::new(),
        unread_count: Default::default(),
        trash_sent_without_asking: false,
    }));
    wait_for(true).await;
    assert!(
        listed(),
        "the smart folder Clients lists the contract draft"
    );
    // The end of a reminder, a dismissed follow-up or a plugin's item
    // leaves the list on screen alone when these say they listed it again,
    // so in a smart folder they must answer that they did not. The archive
    // below calls none of them.
    assert!(
        !win.reminders_changed() && !win.follow_ups_changed() && !win.refresh_plugin_views(),
        "only Remind Me, Send Later, the Outbox, Follow Up and a plugin's folder are listed again \
         by these"
    );
    // One message is too few for a batch, so Gmail gets a `modify`.
    let mut held = gmail.hold("users.messages.modify");
    win.perform(
        vec![Target::thread(account_id, "t-invite")],
        MailAction::Triage(TriageAction::Archive),
        History::Record,
        None,
    );
    assert!(
        !listed(),
        "an archive taken in the smart folder takes the row at once"
    );
    {
        let entered = std::pin::pin!(held.entered());
        let late = std::pin::pin!(glib::timeout_future(Duration::from_secs(10)));
        assert!(
            matches!(
                futures::future::select(entered, late).await,
                futures::future::Either::Left(_)
            ),
            "the archive reaches Gmail's users.messages.modify"
        );
    }
    // The store has the archive before Gmail answers, and the refresh its
    // change asks for runs meanwhile. This window gets no engine events,
    // so the check asks for that refresh itself.
    win.listing
        .changed(vec![(account_id, "t-invite".to_owned())]);
    for _ in 0..200 {
        if win.in_flight.withheld() {
            break;
        }
        glib::timeout_future(Duration::from_millis(50)).await;
    }
    assert!(
        win.in_flight.withheld() && !listed(),
        "a refresh while Gmail waits keeps the row out"
    );
    let whole = win.listing.generation();
    held.release();
    wait_for(true).await;
    assert!(
        listed(),
        "the archived conversation, still in Clients, lists there again once Gmail has it"
    );
    assert_eq!(
        win.listing.generation(),
        whole,
        "the end of the archive reads the conversation again rather than listing Clients whole"
    );
}

#[cfg(test)]
mod tests {
    use mailrs_domain::Target;
    use mailrs_sync::TriageAction;

    use super::*;

    #[test]
    fn undo_pressed_while_the_action_runs_waits_for_it() {
        let run = Run::new(1);
        assert_eq!(run.undo(), Pressed::Later, "nothing to undo yet");
        let recorded = record();
        assert_eq!(
            run.finish(Some(recorded)),
            Some(recorded),
            "undone once it ends"
        );
        assert_eq!(run.undo(), Pressed::Nothing, "and only once");
    }

    /// Ctrl+Z takes back every action of the newest press, such as each
    /// account's share of one drop on a smart folder, and leaves an
    /// earlier press under the same toast for the next Ctrl+Z.
    #[test]
    fn the_keyboard_takes_back_the_newest_press_whole() {
        let run = |press| {
            let run = Rc::new(Run::new(1));
            run.press.set(press);
            run
        };
        let (earlier, first, newest) = (run(1), run(2), run(2));
        let runs = [Rc::clone(&earlier), Rc::clone(&first), Rc::clone(&newest)];

        let taken = keyboard_undo_runs(&runs, &newest);
        assert_eq!(taken.len(), 2);
        assert!(Rc::ptr_eq(&taken[0], &first) && Rc::ptr_eq(&taken[1], &newest));

        let elsewhere = run(3);
        let older = keyboard_undo_runs(&runs, &elsewhere);
        assert!(
            older.len() == 1 && Rc::ptr_eq(&older[0], &elsewhere),
            "a newer action off the toast is the one taken back"
        );
    }

    #[test]
    fn undo_after_the_action_ended_takes_its_own_record() {
        let run = Run::new(1);
        let recorded = record();
        assert_eq!(run.finish(Some(recorded)), None);
        assert_eq!(run.undo(), Pressed::Now(recorded));
        assert_eq!(run.undo(), Pressed::Nothing);
    }

    #[test]
    fn a_failed_action_leaves_nothing_to_undo() {
        let run = Run::new(1);
        assert_eq!(run.finish(None), None);
        assert_eq!(run.undo(), Pressed::Nothing);
    }

    #[test]
    fn the_keyboard_reaches_the_newest_action_only_while_it_runs() {
        let in_flight = InFlight::default();
        let run = Rc::new(Run::new(1));
        in_flight.newest.replace(Some(Rc::clone(&run)));
        assert!(in_flight.newest_running().is_some());
        run.finish(Some(record()));
        assert!(
            in_flight.newest_running().is_none(),
            "then the undo stack answers"
        );
    }

    #[test]
    fn rows_stay_out_until_their_action_arrives() {
        let in_flight = InFlight::default();
        let row = |id: &str| ThreadSummary {
            account_id: 1,
            id: id.into(),
            ..Default::default()
        };
        let leaving = in_flight.leave(&[Target::thread(1, "t1")]);
        let untouched = in_flight.leave(&[Target::thread(1, "t3")]);
        let kept = in_flight.keep_out(vec![row("t1"), row("t2")]);
        assert_eq!(
            kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["t2"]
        );
        // A later refresh that keeps nothing out leaves the mark.
        in_flight.keep_out(vec![row("t2")]);
        // The unmarked action ends first, while the marked one still runs,
        // and a newer unmarked one starts.
        assert!(!in_flight.arrived(untouched), "no refresh listed t3");
        let later = in_flight.leave(&[Target::thread(1, "t4")]);
        assert!(in_flight.arrived(leaving), "a refresh kept t1 out");
        assert!(!in_flight.arrived(later), "none kept t4 out");
        assert_eq!(in_flight.keep_out(vec![row("t1")]).len(), 1);
    }

    #[test]
    fn a_drop_across_accounts_shares_one_toast() {
        let move_to = |folder: &str| MailAction::Triage(TriageAction::MoveTo(folder.into()));
        let trash = MailAction::Triage(TriageAction::Trash);
        let moved = Some("Moved to Receipts");
        // Each account files into its own folder id under the same words.
        assert!(joins(
            (&move_to("Label_1"), moved),
            (&move_to("INBOX.Receipts"), moved)
        ));
        assert!(!joins(
            (&move_to("Label_1"), moved),
            (&move_to("Label_2"), Some("Moved to Bills"))
        ));
        assert!(joins((&trash, None), (&trash, None)), "worded by count");
        assert!(!joins((&trash, None), (&move_to("Label_1"), None)));
        assert!(
            !joins((&trash, None), (&trash, Some("Blocked ann@example.com"))),
            "words stand apart from a count"
        );
    }

    fn record() -> Recorded {
        mailrs_sync::Recorded::for_tests(7)
    }
}
