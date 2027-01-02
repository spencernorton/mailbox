//! The line under a column's top bar while the column is scrolled.
//!
//! libadwaita draws that line inside the scrolled window, which ends where
//! the column's resize handle begins, so the line stopped short of the
//! divider and of the bar beside it. Here it lies over the whole column,
//! the handle included, at the height the scrolled window starts at.

use adw::prelude::*;
use gtk::gdk;

/// Takes the line from the scrolled window to the one drawn here
/// (`style.css`).
const SCROLLER: &str = "edge-across";

/// `body`, the column with its resize handle, under the lines for what
/// scrolls inside `contents`, the pages the column can show.
pub(super) fn across(body: &gtk::Box, contents: &[&gtk::Widget]) -> gtk::Overlay {
    let overlay = gtk::Overlay::builder().child(body).build();
    let mut lines = Vec::new();
    for scroller in contents.iter().flat_map(|page| scrollers(page)) {
        scroller.add_css_class(SCROLLER);
        let line = gtk::Box::builder()
            .css_classes(["scroll-edge"])
            .can_target(false)
            .visible(false)
            .build();
        overlay.add_overlay(&line);
        follow(&line, &scroller);
        lines.push((line.downgrade(), scroller.downgrade()));
    }
    overlay.connect_get_child_position(move |overlay, child| {
        let (_, scroller) = lines.iter().find(|(line, _)| {
            line.upgrade()
                .is_some_and(|line| line.upcast_ref::<gtk::Widget>() == child)
        })?;
        let top = scroller.upgrade()?.compute_bounds(overlay)?.y();
        let height = child.measure(gtk::Orientation::Vertical, -1).1;
        Some(gdk::Rectangle::new(
            0,
            top.round() as i32,
            overlay.width(),
            height,
        ))
    });
    overlay
}

/// The scrolled windows in `widget` that are not inside another one or in
/// a popover.
fn scrollers(widget: &gtk::Widget) -> Vec<gtk::ScrolledWindow> {
    if let Some(scroller) = widget.downcast_ref::<gtk::ScrolledWindow>() {
        return vec![scroller.clone()];
    }
    let mut found = Vec::new();
    if widget.is::<gtk::Native>() {
        return found;
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        found.extend(scrollers(&widget));
        child = widget.next_sibling();
    }
    found
}

/// Shows `line` while `scroller` is on screen and not at its top.
fn follow(line: &gtk::Box, scroller: &gtk::ScrolledWindow) {
    let (line, seen) = (line.downgrade(), scroller.downgrade());
    let update = move || {
        if let (Some(line), Some(scroller)) = (line.upgrade(), seen.upgrade()) {
            let at = scroller.vadjustment();
            line.set_visible(scroller.is_mapped() && at.value() > at.lower());
        }
    };
    let adjustment = scroller.vadjustment();
    adjustment.connect_value_changed({
        let update = update.clone();
        move |_| update()
    });
    adjustment.connect_changed({
        let update = update.clone();
        move |_| update()
    });
    scroller.connect_map({
        let update = update.clone();
        move |_| update()
    });
    scroller.connect_unmap(move |_| update());
}

#[cfg(test)]
pub(super) mod checks {
    use super::*;
    use crate::ui::window::checks::wait_for;

    /// The line comes with the first scroll, covers the resize handle too,
    /// starts where the list does, and goes at the top and with the page.
    pub(crate) async fn run() {
        let rows = gtk::Box::builder().height_request(2000).build();
        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&rows)
            .build();
        let pages = gtk::Stack::new();
        pages.add_named(&scroller, Some("list"));
        pages.add_named(&gtk::Label::new(Some("Empty")), Some("empty"));
        let view = adw::ToolbarView::builder().content(&pages).build();
        view.add_top_bar(&gtk::Box::builder().height_request(46).build());
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.append(&view);
        body.append(&gtk::Box::builder().width_request(8).build());
        let column = across(&body, &[view.upcast_ref()]);
        let window = gtk::Window::builder()
            .default_width(300)
            .default_height(400)
            .child(&column)
            .build();
        window.present();
        let line = body.next_sibling().expect("the line lies over the column");
        let at = scroller.vadjustment();
        assert!(wait_for(|| at.upper() > at.page_size() && at.page_size() > 1.0).await);
        assert!(!line.is_visible(), "nothing is under the bar yet");

        at.set_value(40.0);
        assert!(wait_for(|| line.is_visible() && line.width() > 0).await);
        let place = line.compute_bounds(&column).expect("the line is laid out");
        assert_eq!((place.x(), place.y()), (0.0, 46.0));
        assert_eq!(line.width(), column.width(), "the line meets the divider");

        pages.set_visible_child_name("empty");
        assert!(wait_for(|| !line.is_visible()).await, "its page is gone");
        pages.set_visible_child_name("list");
        assert!(wait_for(|| line.is_visible()).await);
        at.set_value(0.0);
        assert!(!line.is_visible(), "the list is at its top again");
        window.destroy();
    }
}
