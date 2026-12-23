//! Executing plugin folder drops, context-menu actions, local cross-account
//! auto-unsubscribe jobs, and external plugin commands inside [`MainWindow`].

use std::rc::Rc;

use gtk::glib;
use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{Account, Label, Role, Target};
use mailrs_store::plugins::{self as store_plugins, PluginItem};
use mailrs_store::unsubscribes::How;
use mailrs_sync::{History, MailAction, MovedFrom, PluginMailbox, TriageAction};

use super::MainWindow;
use super::press::Press;
use super::senders::Left;
use crate::plugins::{
    Contributions, ExternalCommand, LocalAfterAction, PluginActionContribution, PluginHostAction,
    auto_unsubscribe, external, find_user_folder, move_by_name, named_from, without_hidden,
};
use crate::ui::Mailbox;
use crate::ui::conversation::ConversationView;
use crate::ui::unsubscribe::{self, summary};
use crate::unsubscribe::{Unsubscribe, choose_with_body, only_a_code};
use crate::unsubscribe_page::{
    Adviser, Outcome, PageBrowser, finish, model_adviser, on_this_network, prepare,
};

impl MainWindow {
    /// What the enabled plugins add, read from the registry once.
    pub(super) fn plugin_contributions(&self) -> Contributions {
        let settings = self.settings();
        self.app
            .upgrade()
            .map(|app| app.plugins_with(|registry| registry.contributions(&settings)))
            .unwrap_or_default()
    }

    /// Puts the plugin menu actions on the main conversation view and every
    /// open separate conversation window.
    pub(super) fn sync_plugin_menus(&self, actions: &[PluginActionContribution]) {
        for view in self.views() {
            view.set_plugin_actions(actions);
        }
    }

    /// Follows every account's folder of each of `names`, such as
    /// `Unsubscribe Queue`, so Graph and IMAP keep a folder listed by name
    /// synced.
    pub(super) fn follow_named_folders(&self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        for (account, labels) in self.accounts_with_labels(false) {
            for name in names {
                let (Some(label), Some(sync)) = (
                    find_user_folder(&labels, name),
                    self.core.account(account.id),
                ) else {
                    continue;
                };
                let (account_id, folder_id) = (account.id, label.id.clone());
                self.core.spawn(async move {
                    if let Err(err) = sync.follow_mailbox(&folder_id).await {
                        tracing::debug!(
                            account = account_id,
                            folder = %folder_id,
                            error = %err,
                            "could not follow a folder listed by name"
                        );
                    }
                });
            }
        }
    }

    /// Handles mail dragged from any account(s) onto a unified plugin folder.
    pub(super) fn drop_on_plugin(
        self: &Rc<Self>,
        mailbox: PluginMailbox,
        targets: Vec<Target>,
    ) -> bool {
        if targets.is_empty() {
            return false;
        }
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let accounts = self.accounts_with_labels(mailbox.plugin_id == auto_unsubscribe::ID);
        let settings = self.settings();
        let planned = app.plugins_with(|registry| {
            registry.plan_drop(
                &mailbox.plugin_id,
                &mailbox.folder_id,
                targets,
                accounts,
                &settings,
            )
        });
        if planned.is_empty() {
            return false;
        }
        let view = Rc::clone(&self.conversation);
        self.execute_plugin_actions(
            &mailbox.plugin_id,
            &mailbox.folder_id,
            &view,
            self.shown(),
            planned,
        );
        true
    }

    /// Handles a plugin menu item in `view`: the main window acts on the list
    /// selection, or else its open conversation, and a separate window on its
    /// own conversation.
    pub(super) fn invoke_plugin_action(
        self: &Rc<Self>,
        view: &Rc<ConversationView>,
        plugin_id: &str,
        action_id: &str,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let selected = match Rc::ptr_eq(view, &self.conversation) {
            true => self.list.selected_rows(),
            false => Vec::new(),
        };
        let targets: Vec<Target> = match selected.is_empty() {
            false => selected.iter().map(|row| Target::from_row(row)).collect(),
            true => view.read(|open| open.target()).into_iter().collect(),
        };
        if targets.is_empty() {
            return;
        }
        let accounts = self.accounts_with_labels(plugin_id == auto_unsubscribe::ID);
        let settings = self.settings();
        let folder_id = self
            .plugin_contributions()
            .folders
            .into_iter()
            .find(|f| f.plugin_id == plugin_id)
            .map(|f| f.folder_id)
            .unwrap_or_default();
        let planned = app.plugins_with(|registry| {
            registry.plan_action(plugin_id, action_id, targets, accounts, &settings)
        });
        if !planned.is_empty() {
            let listed = self.mailbox_of(view);
            self.execute_plugin_actions(plugin_id, &folder_id, view, listed, planned);
        }
    }

    /// Every mail account with its folders. Auto-Unsubscribe also routes
    /// into a folder the account hides, as it always has, so it asks for
    /// those with `keep_hidden`.
    pub(super) fn accounts_with_labels(&self, keep_hidden: bool) -> Vec<(Account, Vec<Label>)> {
        let accounts = self
            .mail_accounts()
            .into_iter()
            .map(|account| {
                let labels = self.labels_of(account.id);
                (account, labels)
            })
            .collect();
        match self.app.upgrade() {
            Some(app) if !keep_hidden => without_hidden(accounts, |id| app.hidden_labels(id)),
            _ => accounts,
        }
    }

    /// The place mail listed in `mailbox` sits, which a move on a folder
    /// account takes it out of. A smart folder lists each account's own
    /// shown folder of its name, which only the window's folder lists
    /// know; every other mailbox names its place itself.
    pub(super) fn moved_from(&self, mailbox: &Mailbox) -> MovedFrom {
        if let Mailbox::Smart(smart) = mailbox
            && let Some(name) = smart.lists_folder()
        {
            return named_from(&self.accounts_with_labels(false), name);
        }
        mailbox.moved_from()
    }

    /// Carries out what a plugin planned for mail listed in `mailbox` and
    /// reached from `view`.
    pub(super) fn execute_plugin_actions(
        self: &Rc<Self>,
        plugin_id: &str,
        folder_id: &str,
        view: &Rc<ConversationView>,
        mailbox: Mailbox,
        actions: Vec<PluginHostAction>,
    ) {
        let from = self.moved_from(&mailbox);
        let mut spelled: Option<String> = None;
        // One drop or menu item moves each account's mail, and Ctrl+Z
        // takes all of it back.
        self.in_flight.one_press(|| {
            for action in actions {
                match action {
                    PluginHostAction::MoveToAccountFolder {
                        account_id,
                        folder_id: dest_folder_id,
                        folder_name,
                        targets,
                    } => {
                        // Each account's folder of one name, in whatever case, words the toast alike, so the moves share one toast and its Undo, as named_drops does.
                        let first = spelled.get_or_insert_with(|| folder_name.clone());
                        let name = match first.eq_ignore_ascii_case(&folder_name) {
                            true => first.clone(),
                            false => folder_name,
                        };
                        // A drop on that folder, so mail leaves the Trash or Spam and the list it was picked from, and the inbox too, as the plain move here did.
                        let folder = Mailbox::Label {
                            account_id,
                            label_id: dest_folder_id.clone(),
                            name,
                        };
                        self.drop_in_folder(view, mailbox.clone(), targets, Press::File(folder));
                        if let Some(sync) = self.core.account(account_id) {
                            self.core.spawn(async move {
                                let _ = sync.follow_mailbox(&dest_folder_id).await;
                            });
                        }
                    }
                    PluginHostAction::RunLocalUnsubscribe { targets, after } => {
                        self.run_local_auto_unsubscribe(
                            plugin_id.to_string(),
                            folder_id.to_string(),
                            targets,
                            after,
                            from.clone(),
                        );
                    }
                    PluginHostAction::RunExternalCommand(command) => {
                        self.run_external_plugin_command(command, mailbox.clone());
                    }
                    PluginHostAction::RecordItem {
                        plugin_id,
                        folder_id,
                        targets,
                        status,
                        summary,
                        detail_url,
                    } => {
                        let this = Rc::clone(self);
                        glib::spawn_future_local(async move {
                            this.finish_plugin_items(
                                &plugin_id, &folder_id, &targets, &status, &summary, detail_url,
                            )
                            .await;
                        });
                    }
                    PluginHostAction::Toast(msg) => self.toast(&msg),
                }
            }
        });
    }

    /// Runs Mailbox's built-in cross-account auto-unsubscribe ladder for the
    /// dropped targets, one after another, without modal interruptions (the
    /// explicit drop into the Auto-Unsubscribe folder is the user's consent).
    fn run_local_auto_unsubscribe(
        self: &Rc<Self>,
        plugin_id: String,
        folder_id: String,
        targets: Vec<Target>,
        after: LocalAfterAction,
        from: MovedFrom,
    ) {
        // The run holds the window to its last target: every target was
        // written as "processing" up front, and one the run left behind
        // would stay that way for good.
        let this = Rc::clone(self);
        // Busy to the last target, so the restart after the last window closes cannot cut off one waiting on a page.
        let busy = self.core.hold_busy();
        glib::spawn_future_local(async move {
            let _busy = busy;
            this.finish_plugin_items(
                &plugin_id,
                &folder_id,
                &targets,
                "processing",
                &gettext("Unsubscribing…"),
                None,
            )
            .await;
            // shortcut: after the window closes, the run's toasts and view refreshes land on a window nobody sees; move the steps into a run with a Wanted if they must reach a window opened in its place.
            for target in targets {
                let account_id = target.account_id;
                let thread_id = target.thread_id.clone();
                let finished = std::slice::from_ref(&target);

                let tid_for_read = thread_id.clone();
                let messages = match this
                    .core
                    .read(move |c| {
                        mailrs_store::messages::thread_messages(c, account_id, &tid_for_read)
                    })
                    .await
                {
                    Ok(msgs) => msgs,
                    Err(err) => {
                        this.finish_plugin_items(
                            &plugin_id,
                            &folder_id,
                            finished,
                            "failed",
                            &err.to_string(),
                            None,
                        )
                        .await;
                        this.toast(&err.to_string());
                        continue;
                    }
                };

                let candidate = target
                    .message_id
                    .as_deref()
                    .and_then(|mid| messages.iter().find(|m| m.id == mid))
                    .or_else(|| {
                        messages
                            .iter()
                            .rev()
                            .find(|m| !m.in_role(Role::Sent) && !m.in_role(Role::Drafts))
                    })
                    .or_else(|| messages.last());

                let Some(meta) = candidate.cloned() else {
                    let msg = gettext("This conversation has no messages to unsubscribe from");
                    this.finish_plugin_items(
                        &plugin_id, &folder_id, finished, "no_link", &msg, None,
                    )
                    .await;
                    this.toast(&msg);
                    continue;
                };

                let sender = meta
                    .from
                    .as_ref()
                    .map(|a| a.display().to_string())
                    .unwrap_or_else(|| gettext("this list"));
                let sender_email = meta
                    .from
                    .as_ref()
                    .map(|a| a.email.clone())
                    .unwrap_or_default();
                let sent_to: Vec<String> = meta
                    .to
                    .iter()
                    .chain(meta.cc.iter())
                    .map(|a| a.email.clone())
                    .collect();

                // Fast path: RFC 8058 One-Click header already cached in metadata.
                let mut method =
                    choose_with_body(meta.list_unsubscribe.as_deref(), meta.one_click, None);
                if !matches!(method, Some(Unsubscribe::OneClick(_)))
                    && let Some(sync) = this.core.account(account_id)
                {
                    let msg_id = meta.id.clone();
                    if let Ok(body) = this
                        .core
                        .call(async move { sync.body(&msg_id).await })
                        .await
                    {
                        let header = body
                            .list_unsubscribe
                            .as_deref()
                            .or(meta.list_unsubscribe.as_deref());
                        let one_click = body.one_click_unsubscribe || meta.one_click;
                        method = choose_with_body(header, one_click, body.html.as_deref());
                    }
                }

                let Some(method) = method else {
                    let status_line = gettext("No unsubscribe link found");
                    this.finish_plugin_items(
                        &plugin_id,
                        &folder_id,
                        finished,
                        "no_link",
                        &status_line,
                        None,
                    )
                    .await;
                    this.toast(&fill(
                        &gettext("No unsubscribe link found for {sender}"),
                        &[("sender", &sender)],
                    ));
                    continue;
                };

                let account_email = this
                    .account(account_id)
                    .map(|a| a.email)
                    .unwrap_or_default();
                let mine: Vec<String> = this
                    .settings_with(|s| s.senders(&account_email))
                    .into_iter()
                    .map(|a| a.email)
                    .collect();
                let address = unsubscribe::sent_to(&sent_to, &mine, &account_email);

                let (how, method_label) = match &method {
                    Unsubscribe::OneClick(_) => (How::OneClick, gettext("One-Click")),
                    Unsubscribe::Email { .. } => (How::Email, gettext("Email")),
                    Unsubscribe::Page(_) | Unsubscribe::BodyLink(_) => {
                        (How::Page, gettext("Web page"))
                    }
                };

                // This run shows no dialog. Words the sender chose, and a page
                // on this network, wait for the person instead.
                let outcome = match &method {
                    Unsubscribe::Email { subject, body, .. } if !only_a_code(subject, body) => {
                        this.finish_plugin_items(
                            &plugin_id,
                            &folder_id,
                            finished,
                            "needs_review",
                            &gettext("Needs manual confirmation"),
                            None,
                        )
                        .await;
                        this.toast(&fill(
                            &gettext(
                                "{sender} wants a written request. Open the message and press Unsubscribe to read it first.",
                            ),
                            &[("sender", &sender)],
                        ));
                        continue;
                    }
                    Unsubscribe::OneClick(url)
                    | Unsubscribe::Page(url)
                    | Unsubscribe::BodyLink(url)
                        if on_this_network(url) && !this.core.demo =>
                    {
                        Outcome::OpenInBrowser(url.clone())
                    }
                    Unsubscribe::OneClick(_) | Unsubscribe::Email { .. } => {
                        match this.leave_list(account_id, method.clone(), &address).await {
                            Left::Ended(outcome) => outcome,
                            Left::Waiting => {
                                let waiting_summary =
                                    gettext("Unsubscribe email waiting in Outbox");
                                this.finish_plugin_items(
                                    &plugin_id,
                                    &folder_id,
                                    finished,
                                    "queued",
                                    &waiting_summary,
                                    None,
                                )
                                .await;
                                this.toast(&fill(
                                    &gettext(
                                        "The request to leave {sender} waits in the Outbox. It goes out as soon as it can.",
                                    ),
                                    &[("sender", &sender)],
                                ));
                                continue;
                            }
                        }
                    }
                    Unsubscribe::Page(url) | Unsubscribe::BodyLink(url) => {
                        let browser = Rc::new(PageBrowser::new());
                        let ai = this.settings_with(|s| s.ai.clone());
                        let adviser = model_adviser(&ai, this.core.runtime());
                        let adviser_ref = adviser.as_ref().map(|a| a as &dyn Adviser);
                        let prepared = prepare(&*browser, adviser_ref, url, &address).await;
                        finish(&*browser, &prepared).await
                    }
                };

                match outcome {
                    Outcome::Done => {
                        this.left_list(account_id, &thread_id);
                        this.keep_left(account_id, sender_email, how).await;
                        let done_summary = fill(
                            &gettext("Unsubscribed ({method})"),
                            &[("method", &method_label)],
                        );
                        this.finish_plugin_items(
                            &plugin_id,
                            &folder_id,
                            finished,
                            "unsubscribed",
                            &done_summary,
                            None,
                        )
                        .await;
                        match after {
                            LocalAfterAction::Archive => {
                                this.perform_from(
                                    vec![target],
                                    MailAction::Triage(TriageAction::Archive),
                                    History::Record,
                                    Some(summary(&sender, &Outcome::Done)),
                                    from.clone(),
                                    None,
                                );
                            }
                            LocalAfterAction::Trash => {
                                this.perform_from(
                                    vec![target],
                                    MailAction::Triage(TriageAction::Trash),
                                    History::Record,
                                    Some(summary(&sender, &Outcome::Done)),
                                    from.clone(),
                                    None,
                                );
                            }
                            LocalAfterAction::Keep => {
                                this.toast(&summary(&sender, &Outcome::Done));
                            }
                        }
                    }
                    Outcome::OpenInBrowser(url) | Outcome::Unclear(url) => {
                        let review_summary = gettext("Needs manual confirmation");
                        this.finish_plugin_items(
                            &plugin_id,
                            &folder_id,
                            finished,
                            "needs_review",
                            &review_summary,
                            Some(url.clone()),
                        )
                        .await;
                        this.toast_opening(
                            &fill(
                                &gettext("{sender} needs confirmation on its unsubscribe page"),
                                &[("sender", &sender)],
                            ),
                            &url,
                        );
                    }
                    Outcome::Failed(reason) => {
                        let fail_summary =
                            fill(&gettext("Failed: {reason}"), &[("reason", &reason)]);
                        this.finish_plugin_items(
                            &plugin_id,
                            &folder_id,
                            finished,
                            "failed",
                            &fail_summary,
                            None,
                        )
                        .await;
                        this.toast(&summary(&sender, &Outcome::Failed(reason)));
                    }
                }
            }
        });
    }

    /// Writes one item per target in one write, then refreshes once.
    async fn finish_plugin_items(
        &self,
        plugin_id: &str,
        folder_id: &str,
        targets: &[Target],
        status: &str,
        summary_text: &str,
        detail_url: Option<String>,
    ) {
        write_plugin_items(
            &self.core,
            plugin_id,
            folder_id,
            targets,
            status,
            summary_text,
            detail_url,
        )
        .await;
        self.refresh_plugin_views();
    }

    /// Runs a plugin's script on mail listed in `listed`, and carries out
    /// its answer.
    fn run_external_plugin_command(self: &Rc<Self>, command: ExternalCommand, listed: Mailbox) {
        let from = self.moved_from(&listed);
        let ExternalCommand {
            plugin_id,
            folder_id,
            plugin_dir,
            command,
            action_id,
            network,
            targets,
        } = command;
        let this = Rc::clone(self);
        let core = Rc::clone(&self.core);
        let emails: Vec<String> = targets
            .iter()
            .map(|t| {
                self.account(t.account_id)
                    .map(|a| a.email)
                    .unwrap_or_default()
            })
            .collect();
        let plugin_settings = self
            .app
            .upgrade()
            .map(|app| {
                app.settings_with(|s| {
                    app.plugins_with(|registry| registry.script_settings(&plugin_id, s))
                })
            })
            .unwrap_or_default();
        glib::spawn_future_local(async move {
            let mut payload_messages = Vec::with_capacity(targets.len());
            for (target, account_email) in targets.iter().zip(emails) {
                let aid = target.account_id;
                let tid = target.thread_id.clone();
                let summary_row = core
                    .read(move |c| mailrs_store::threads::get_thread(c, aid, &tid))
                    .await
                    .ok()
                    .flatten();
                let (subject, from_display, snippet, date) = match summary_row {
                    Some(row) => (row.subject, row.from, row.snippet, row.last_message_at),
                    None => (String::new(), String::new(), String::new(), 0),
                };
                payload_messages.push(external::PayloadMessage {
                    account_id: target.account_id,
                    account_email,
                    thread_id: target.thread_id.clone(),
                    message_id: target.message_id.clone(),
                    subject,
                    from: from_display,
                    snippet,
                    date,
                });
            }
            let event = action_id.as_ref().map_or("drop", |_| "action");
            let payload = external::CommandPayload {
                event: event.into(),
                plugin_id: plugin_id.clone(),
                folder_id: folder_id.clone(),
                action_id,
                settings: plugin_settings,
                messages: payload_messages,
                meeting: None,
            };
            let result = core
                .call(async move {
                    external::run_command(&plugin_dir, &command, network, &payload)
                        .await
                        .map_err(anyhow::Error::msg)
                })
                .await;
            // The run holds the window, for at most the script's 30 seconds,
            // so the whole answer is carried out even when the window closed
            // while it ran; a toast then has no window to show in.
            if let Ok(resp) = &result
                && let Some(status) = &resp.status
            {
                write_plugin_items(
                    &core,
                    &plugin_id,
                    &folder_id,
                    &targets,
                    status,
                    resp.summary.as_deref().unwrap_or_default(),
                    resp.detail_url.clone(),
                )
                .await;
            }
            let resp = match result {
                Ok(resp) => resp,
                Err(err) => {
                    return this.toast(&fill(
                        &gettext("Plugin failed: {reason}"),
                        &[("reason", &err.to_string())],
                    ));
                }
            };
            if let Some(folder_name) = resp
                .move_to_folder
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let (moves, _) =
                    move_by_name(&targets, &this.accounts_with_labels(false), folder_name);
                // As a plugin's linked folder moves it: a drop on each account's folder, under one Undo.
                let view = Rc::clone(&this.conversation);
                this.execute_plugin_actions(&plugin_id, &folder_id, &view, listed, moves);
            } else if let Some(triage) = resp.triage.as_deref() {
                let act = match triage {
                    "archive" => Some(TriageAction::Archive),
                    "trash" => Some(TriageAction::Trash),
                    _ => None,
                };
                if let Some(triage_action) = act {
                    this.perform_from(
                        targets.clone(),
                        MailAction::Triage(triage_action),
                        History::Record,
                        None,
                        from,
                        None,
                    );
                }
            }
            if let Some(toast) = resp.toast.as_deref().filter(|t| !t.trim().is_empty()) {
                if let Some(url) = resp.detail_url.as_deref() {
                    this.toast_opening(toast, url);
                } else {
                    this.toast(toast);
                }
            }
            if resp.status.is_some() {
                this.refresh_plugin_views();
            }
        });
    }

    /// Removes the items a plugin's folder holds for the targets'
    /// conversations, as a person takes their mail out of it.
    pub(super) async fn remove_plugin_items(
        &self,
        plugin_id: String,
        folder_id: String,
        targets: Vec<Target>,
    ) {
        let removed = self
            .core
            .write(move |c| {
                for target in &targets {
                    // One message of a longer conversation leaves the
                    // conversation, and its item, where they are.
                    if target.message_id.is_some()
                        && mailrs_store::threads::get_thread(
                            c,
                            target.account_id,
                            &target.thread_id,
                        )?
                        .is_some_and(|thread| thread.message_count > 1)
                    {
                        continue;
                    }
                    store_plugins::remove_item(
                        c,
                        &plugin_id,
                        &folder_id,
                        target.account_id,
                        &target.thread_id,
                    )?;
                }
                Ok(())
            })
            .await;
        if let Err(err) = removed {
            tracing::warn!(error = %err, "could not remove a plugin's items");
        }
    }

    /// Reads the plugin folders' counts again, and lists again a plugin
    /// folder on screen. Answers whether one was.
    pub(crate) fn refresh_plugin_views(&self) -> bool {
        if let Some(app) = self.app.upgrade() {
            app.unread().changed();
        }
        let shown = matches!(self.shown(), mailrs_sync::Mailbox::Plugin(_));
        if shown {
            self.listing.reload();
        }
        shown
    }
}

/// Writes one item per target in one write. It needs only the core, so a
/// run can record what it did after its window has gone.
async fn write_plugin_items(
    core: &crate::core::Core,
    plugin_id: &str,
    folder_id: &str,
    targets: &[Target],
    status: &str,
    summary_text: &str,
    detail_url: Option<String>,
) {
    let now = chrono::Utc::now().timestamp_millis();
    let items: Vec<PluginItem> = targets
        .iter()
        .map(|target| PluginItem {
            plugin_id: plugin_id.to_string(),
            folder_id: folder_id.to_string(),
            account_id: target.account_id,
            thread_id: target.thread_id.clone(),
            message_id: target.message_id.clone(),
            status: status.to_string(),
            summary: summary_text.to_string(),
            detail_url: detail_url.clone(),
            metadata_json: "{}".into(),
            created_at: now,
            updated_at: now,
        })
        .collect();
    let _ = core
        .write(move |c| {
            for item in &items {
                store_plugins::upsert_item(c, item)?;
            }
            Ok(())
        })
        .await;
}

/// A plugin run whose window closes still finishes: the built-in
/// unsubscribe run reaches every dropped target, and a script's whole
/// answer is carried out, an archive or a move included. Each window closes
/// before its run is first polled, as one a person closes during a long
/// run, and nothing but the run holds it then. A plugin's item goes only
/// with mail a person takes out of its folder.
#[cfg(test)]
pub(crate) async fn check_runs_outlive_the_window() {
    use std::os::unix::fs::PermissionsExt;

    use gtk::prelude::*;

    let core = crate::core::Core::open(true).expect("isolated demo core");
    // A target the last process left mid-run, as a quit or a crash does.
    let first = core
        .read(mailrs_store::accounts::list_accounts)
        .await
        .unwrap()[0]
        .id;
    write_plugin_items(
        &core,
        auto_unsubscribe::ID,
        "queue",
        &[Target::thread(first, "cut-off")],
        "processing",
        &gettext("Unsubscribing…"),
        None,
    )
    .await;
    let gio = gtk::gio::Application::builder()
        .application_id("io.github.c9dev.PenguinMail.PluginRunTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gio.register(gtk::gio::Cancellable::NONE).unwrap();
    let app = crate::app::App::new(&gio, core, true, None, None);
    let account_id = app.reload_accounts().await.unwrap()[0].0.id;
    // The status a run leaves on a thread's item once it is past
    // "processing", or `None` when it never gets there.
    let settled = |thread_id: &'static str| {
        let core = Rc::clone(&app.core);
        async move {
            for _ in 0..600 {
                let item = core
                    .read(move |c| {
                        store_plugins::get_item(c, "check", "runs", account_id, thread_id)
                    })
                    .await;
                if let Ok(Some(item)) = item
                    && item.status != "processing"
                {
                    return Some(item.status);
                }
                glib::timeout_future(std::time::Duration::from_millis(50)).await;
            }
            None
        }
    };

    // The window's own first reads hold it until they end; after that,
    // only the check does, so without the run's hold it goes at close.
    async fn alone(win: &Rc<MainWindow>) {
        for _ in 0..200 {
            if Rc::strong_count(win) == 1 {
                return;
            }
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
        panic!("something besides the check keeps holding the window");
    }

    // Two conversations with no messages, so each target ends at once.
    let win = MainWindow::new(&app);
    alone(&win).await;
    win.run_local_auto_unsubscribe(
        "check".into(),
        "runs".into(),
        vec![
            Target::thread(account_id, "empty-1"),
            Target::thread(account_id, "empty-2"),
        ],
        LocalAfterAction::Keep,
        MovedFrom::nowhere(),
    );
    let held = Rc::downgrade(&win);
    win.window.close();
    drop(win);
    // Nothing else is under way, so only the run can keep a restart waiting.
    assert!(app.core.busy(), "the run keeps a restart waiting");
    for thread_id in ["empty-1", "empty-2"] {
        assert_eq!(
            settled(thread_id).await.as_deref(),
            Some("no_link"),
            "{thread_id} is handled after the window closed"
        );
    }
    // The app's start wrote it ahead of the run's items, on the store's one writer.
    let left = app
        .core
        .read(move |c| store_plugins::get_item(c, auto_unsubscribe::ID, "queue", first, "cut-off"))
        .await
        .unwrap()
        .expect("the cut-off item stays");
    assert_eq!(
        (left.status.as_str(), left.summary.as_str()),
        ("failed", gettext("Stopped before it finished").as_str()),
        "the app's start fails what the last process left mid-run"
    );
    for _ in 0..200 {
        if held.upgrade().is_none() && !app.core.busy() {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        held.upgrade().is_none(),
        "the run lets the window go when it ends"
    );
    assert!(!app.core.busy(), "a restart waits no longer once it ends");

    // Where a demo message sits, by the store.
    let places = |id: &str| {
        let core = Rc::clone(&app.core);
        let ids = [id.to_string()];
        async move {
            let mut stored = core
                .read(move |c| mailrs_store::messages::by_ids(c, account_id, &ids))
                .await
                .expect("the store reads");
            stored.pop().expect("the sample is stored").held.mailboxes
        }
    };
    // The status of a thread's item in the check's folder, if it has one.
    let item = |thread_id: &'static str| {
        let core = Rc::clone(&app.core);
        async move {
            core.read(move |c| store_plugins::get_item(c, "check", "runs", account_id, thread_id))
                .await
                .expect("the store reads")
                .map(|item| item.status)
        }
    };
    // Waits for every task holding the window to end, the item writes
    // after an action among them.
    async fn released(held: std::rc::Weak<MainWindow>, what: &str) {
        for _ in 0..200 {
            if held.upgrade().is_none() {
                return;
            }
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
        panic!("{what} let the window go when they end");
    }
    let runs = Mailbox::Plugin(PluginMailbox {
        plugin_id: "check".into(),
        folder_id: "runs".into(),
        name: "Runs".into(),
        icon: String::new(),
        linked_folder: None,
        empty_title: String::new(),
        empty_description: String::new(),
        accepts_drop: false,
    });
    let inbox = Mailbox::Unified(crate::ui::Standard::Inbox);

    // Mail a person takes out in a plugin's folder takes the plugin's item
    // with it: an archive, a move into a folder or back to the Inbox, whose
    // rows leave at once, and an archive of a conversation's only message.
    // A mute, an archive of one message of several, the plugin's own
    // archive and move, and an archive taken in another list while the
    // folder is on screen keep the item.
    let marked = [
        "t-lake",
        "t-parcel",
        "t-recipe",
        "t-concert",
        "t-sale",
        "t-news",
        "t-recipes",
        "t-hike",
        "t-arts",
    ]
    .map(|id| Target::thread(account_id, id));
    write_plugin_items(&app.core, "check", "runs", &marked, "queued", "", None).await;
    let win = MainWindow::new(&app);
    alone(&win).await;
    let view = Rc::clone(&win.conversation);
    let press = |target: Target, listed: &Mailbox, scope: super::press::Scope, what: Press| {
        let reach = super::reach::Reach {
            targets: vec![target],
            marks: Default::default(),
            muted: false,
            mailbox: listed.clone(),
        };
        win.press_on(&view, reach, scope, what);
    };
    let carried = super::press::Scope::Carried { open: false };
    let archive = |thread_id: &str, listed: &Mailbox| {
        let button = Press::Button(super::press::Button::Archive);
        press(
            Target::thread(account_id, thread_id),
            listed,
            carried,
            button,
        );
    };
    // Whether the list on screen holds the thread's row.
    let listed = |thread_id: &str| {
        win.list.select(account_id, thread_id, None);
        win.list
            .selected_rows()
            .iter()
            .any(|row| row.id == thread_id)
    };
    let all_listed = || {
        [
            "t-lake",
            "t-recipe",
            "t-sale",
            "t-news",
            "t-recipes",
            "t-hike",
            "t-arts",
        ]
        .iter()
        .all(|id| listed(id))
    };
    win.show_mailbox(runs.clone());
    for _ in 0..200 {
        if all_listed() {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(all_listed(), "the folder lists its items' conversations");
    archive("t-lake", &runs);
    assert!(
        !listed("t-lake"),
        "an archive taken in a plugin's folder takes the row at once"
    );
    // The owner's accounts file in folders, where the label list moves mail
    // with this press. This account is Gmail, so the check covers the press
    // and the item, not a folder server's move.
    let work = Press::Move {
        folder: "Label_work".into(),
        name: "Work".into(),
    };
    press(Target::thread(account_id, "t-news"), &runs, carried, work);
    assert!(
        !listed("t-news"),
        "a move into a folder taken in a plugin's folder takes the row at once"
    );
    let own_inbox = Mailbox::Standard {
        account_id,
        which: crate::ui::Standard::Inbox,
    };
    press(
        Target::thread(account_id, "t-recipes"),
        &runs,
        carried,
        Press::Drop(own_inbox),
    );
    assert!(
        !listed("t-recipes"),
        "a move back to the Inbox taken in a plugin's folder takes the row at once"
    );
    assert!(listed("t-sale"), "the folder lists t-sale, now picked");
    press(
        Target::thread(account_id, "t-sale"),
        &runs,
        super::press::Scope::Shown,
        Press::Mute,
    );
    assert!(
        win.list
            .selected_rows()
            .iter()
            .any(|row| row.id == "t-sale"),
        "a mute in a plugin's folder keeps its row and the reader on it"
    );
    let one = Target {
        account_id,
        thread_id: "t-hike".into(),
        message_id: Some("hike-3".into()),
    };
    let one_of_three = super::press::Scope::Message { alone: false };
    press(
        one,
        &runs,
        one_of_three,
        Press::Button(super::press::Button::Archive),
    );
    assert!(
        listed("t-hike"),
        "an archive of one message keeps its conversation's row"
    );
    let only = Target {
        account_id,
        thread_id: "t-arts".into(),
        message_id: Some("arts-1".into()),
    };
    let only_one = super::press::Scope::Message { alone: true };
    press(
        only,
        &runs,
        only_one,
        Press::Button(super::press::Button::Archive),
    );
    // The plugin's own archive, as Auto-Unsubscribe's after it unsubscribes.
    win.perform_from(
        vec![Target::thread(account_id, "t-recipe")],
        MailAction::Triage(TriageAction::Archive),
        History::Record,
        None,
        MovedFrom::nowhere(),
        None,
    );
    assert!(
        listed("t-recipe"),
        "a plugin's own archive leaves its row in its folder"
    );
    win.show_mailbox(inbox.clone());
    archive("t-parcel", &inbox);
    // The folder comes on screen before the archive taken in the Inbox lands.
    win.show_mailbox(runs.clone());
    let own = PluginHostAction::MoveToAccountFolder {
        account_id,
        folder_id: "Label_work".into(),
        folder_name: "Work".into(),
        targets: vec![Target::thread(account_id, "t-concert")],
    };
    win.execute_plugin_actions("check", "runs", &view, runs.clone(), vec![own]);
    let held = Rc::downgrade(&win);
    win.window.close();
    drop((win, view));
    released(held, "the presses").await;
    let inbox_id = "INBOX".to_string();
    for id in ["lake-1", "parcel-1", "recipe-1", "concert-1"] {
        let held = places(id).await;
        assert!(!held.contains(&inbox_id), "{id} leaves the Inbox: {held:?}");
    }
    assert_eq!(
        item("t-lake").await,
        None,
        "an archive taken in a plugin's folder takes its item"
    );
    assert_eq!(
        item("t-parcel").await.as_deref(),
        Some("queued"),
        "an archive taken in the Inbox keeps a plugin's item, though its folder is on screen as it lands"
    );
    assert_eq!(
        item("t-recipe").await.as_deref(),
        Some("queued"),
        "a plugin's own archive keeps its item"
    );
    assert_eq!(
        item("t-concert").await.as_deref(),
        Some("queued"),
        "a plugin's own move keeps its item"
    );
    for (thread_id, kept, why) in [
        (
            "t-news",
            None,
            "a move into a folder taken in a plugin's folder takes its item",
        ),
        (
            "t-recipes",
            None,
            "a move back to the Inbox taken in a plugin's folder takes its item",
        ),
        (
            "t-sale",
            Some("queued"),
            "a mute in a plugin's folder keeps its item",
        ),
        (
            "t-hike",
            Some("queued"),
            "an archive of one message keeps its conversation's item",
        ),
        (
            "t-arts",
            None,
            "an archive of a conversation's only message takes its item",
        ),
    ] {
        assert_eq!(item(thread_id).await.as_deref(), kept, "{why}");
    }

    if crate::assistant::sources::skills::sandbox::for_tests().is_none() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let win = MainWindow::new(&app);
    alone(&win).await;
    // The scripts run on mail picked in their own folder, which shows as
    // their answers land.
    win.show_mailbox(runs.clone());
    // Each script answers after a pause, well after its window closed.
    for (command, thread_id, answer) in [
        ("send.sh", "sent", r#"{"status":"done","summary":"Sent"}"#),
        (
            "archive.sh",
            "t-bank",
            r#"{"status":"done","triage":"archive"}"#,
        ),
        (
            "file.sh",
            "t-hike",
            r#"{"status":"done","move_to_folder":"Work"}"#,
        ),
    ] {
        let script = root.path().join(command);
        let body = format!("#!/bin/sh\ncat >/dev/null\nsleep 0.5\necho '{answer}'\n");
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        win.run_external_plugin_command(
            ExternalCommand {
                plugin_id: "check".into(),
                folder_id: "runs".into(),
                plugin_dir: root.path().canonicalize().unwrap(),
                command: command.into(),
                action_id: None,
                network: false,
                targets: vec![Target::thread(account_id, thread_id)],
            },
            win.shown(),
        );
    }
    let held = Rc::downgrade(&win);
    win.window.close();
    drop(win);
    assert_eq!(
        settled("sent").await.as_deref(),
        Some("done"),
        "the script's answer is kept after the window closed"
    );
    let (inbox, work) = ("INBOX".to_string(), "Label_work".to_string());
    let (mut bank, mut hike) = (Vec::new(), Vec::new());
    for _ in 0..600 {
        (bank, hike) = (places("bank-1").await, places("hike-1").await);
        if !bank.contains(&inbox) && !hike.contains(&inbox) && hike.contains(&work) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        !bank.contains(&inbox),
        "a script's archive after the window closed takes the mail out of the Inbox: {bank:?}"
    );
    assert!(
        !hike.contains(&inbox) && hike.contains(&work),
        "a script's move after the window closed files the mail in Work: {hike:?}"
    );
    for _ in 0..200 {
        if held.upgrade().is_none() {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        held.upgrade().is_none(),
        "the script's runs let the window go when they end"
    );
    for thread_id in ["t-bank", "t-hike"] {
        assert_eq!(
            item(thread_id).await.as_deref(),
            Some("done"),
            "a script's own archive or move keeps the item it wrote for {thread_id}, with its folder on screen"
        );
    }
}
