//! The Color choice, or on Outlook the Category choice, as one compact
//! row: a drop-down whose entries are each a dot in their colour and a
//! name, the calendar's own colour first. A mailbox with many Outlook
//! categories keeps them in the list, where a row of swatches ran off the
//! side of quick create's popover.
//!
//! The model holds each entry's name, and the factory finds the colour by
//! that name, never by position: the row's closed button is a list item
//! too, whose position is not the selected index
//! (libadwaita-dialog-traps).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use mailrs_domain::Provider;
use mailrs_domain::translate::gettext;

use super::tint;

/// A colour row and what each of its entries stands for.
pub struct ColourPick {
    pub row: adw::ComboRow,
    /// The draft's colour for each entry, in the model's order: `None`
    /// for the calendar's own.
    values: RefCell<Vec<Option<String>>>,
    /// Each entry's name and the colour its dot shows.
    entries: Rc<RefCell<Vec<(String, String)>>>,
    /// The dots' colours, on `display` for as long as the row lives.
    css: gtk::CssProvider,
    display: gdk::Display,
}

/// The style class a dot of `colour` carries; the accent for a colour
/// [`tint::parse_hex`] cannot read.
fn dot_class(colour: &str) -> String {
    match tint::parse_hex(colour) {
        Some((r, g, b)) => format!("colour-{r:02x}{g:02x}{b:02x}"),
        None => "colour-accent".into(),
    }
}

/// The entries a provider offers for an account: the calendar's own
/// colour first, named for what it means there, then each choice, then
/// `current` when the list does not hold it, as a custom colour. Answers
/// the entries as `(name, colour)` and the draft's value for each.
pub fn entries_for(
    provider: Option<Provider>,
    categories: &[(String, String)],
    calendar_colour: &str,
    current: Option<&str>,
) -> (Vec<(String, String)>, Vec<Option<String>>) {
    let choices = super::menu::color_choices(provider, categories);
    let first = if provider == Some(Provider::Microsoft) {
        gettext("No category")
    } else {
        gettext("Calendar color")
    };
    let mut entries = vec![(first, calendar_colour.to_string())];
    let mut values = vec![None];
    for (name, hex) in choices {
        entries.push((name, hex.clone()));
        values.push(Some(hex));
    }
    if let Some(hex) = current
        && !values
            .iter()
            .any(|v| v.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(hex)))
    {
        entries.push((gettext("Custom color"), hex.to_string()));
        values.push(Some(hex.to_string()));
    }
    (entries, values)
}

/// Where `current` sits among `values`: the calendar's own for none.
pub fn picked_index(values: &[Option<String>], current: Option<&str>) -> usize {
    current
        .and_then(|hex| {
            values
                .iter()
                .position(|v| v.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(hex)))
        })
        .unwrap_or(0)
}

impl ColourPick {
    pub fn new(display: &gdk::Display) -> ColourPick {
        let row = adw::ComboRow::builder().title(gettext("Color")).build();
        crate::ui::name_combo_row_items(&row);
        let entries: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let dot = gtk::Box::builder()
                .css_classes(["colour-dot"])
                .valign(gtk::Align::Center)
                .build();
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(22)
                .build();
            let line = gtk::Box::builder().spacing(8).build();
            line.append(&dot);
            line.append(&label);
            item.set_child(Some(&line));
        });
        let bind_entries = Rc::clone(&entries);
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(name) = item.item().and_downcast::<gtk::StringObject>() else {
                return;
            };
            let name = name.string();
            let colour = bind_entries
                .borrow()
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, c)| c.clone())
                .unwrap_or_default();
            let Some(line) = item.child() else { return };
            if let Some(dot) = line.first_child() {
                dot.set_css_classes(&["colour-dot", &dot_class(&colour)]);
                if let Some(label) = dot.next_sibling().and_downcast::<gtk::Label>() {
                    label.set_label(&name);
                }
            }
        });
        row.set_factory(Some(&factory));
        let css = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        ColourPick {
            row,
            values: RefCell::new(Vec::new()),
            entries,
            css,
            display: display.clone(),
        }
    }

    /// Fills the row for an account on `provider` with its Outlook
    /// `categories`, `current` picked, and titles it Category on Outlook.
    /// Answers whether the provider offers any colour of its own.
    pub fn fill(
        &self,
        provider: Option<Provider>,
        categories: &[(String, String)],
        calendar_colour: &str,
        current: Option<&str>,
    ) -> bool {
        let microsoft = provider == Some(Provider::Microsoft);
        self.row.set_title(&if microsoft {
            gettext("Category")
        } else {
            gettext("Color")
        });
        let (entries, values) = entries_for(provider, categories, calendar_colour, current);
        let mut css = String::new();
        for (_, colour) in &entries {
            if let Some((r, g, b)) = tint::parse_hex(colour) {
                let _ = writeln!(
                    css,
                    ".colour-dot.colour-{r:02x}{g:02x}{b:02x} {{ background-color: #{r:02x}{g:02x}{b:02x}; }}"
                );
            }
        }
        self.css.load_from_string(&css);
        let offers = entries.len() > 1;
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        let model = gtk::StringList::new(&names);
        let picked = picked_index(&values, current);
        self.entries.replace(entries);
        self.values.replace(values);
        self.row.set_model(Some(&model));
        self.row.set_selected(picked as u32);
        offers
    }

    /// The colour the entry at `index` gives the draft: `None` for the
    /// calendar's own.
    pub fn value_at(&self, index: u32) -> Option<String> {
        self.values.borrow().get(index as usize).cloned().flatten()
    }
}

/// An event window makes a row each time it opens, so each takes its
/// colours off the display again as it goes.
impl Drop for ColourPick {
    fn drop(&mut self) {
        gtk::style_context_remove_provider_for_display(&self.display, &self.css);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlook_lists_its_categories_after_none() {
        let categories = vec![
            ("Finance".to_string(), "#e74856".to_string()),
            ("Travel".to_string(), "#0078d4".to_string()),
        ];
        let (entries, values) =
            entries_for(Some(Provider::Microsoft), &categories, "#00ff00", None);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names[1..], ["Finance", "Travel"]);
        assert_eq!(values[0], None, "the first entry leaves the calendar's colour");
        assert_eq!(values[2].as_deref(), Some("#0078d4"));
    }

    #[test]
    fn a_colour_the_list_lacks_shows_as_custom_and_stays_picked() {
        let (entries, values) =
            entries_for(Some(Provider::Microsoft), &[], "#00ff00", Some("#123456"));
        assert_eq!(entries.len(), 2);
        assert_eq!(picked_index(&values, Some("#123456")), 1);
        assert_eq!(picked_index(&values, None), 0);
        assert_eq!(picked_index(&values, Some("#ABCDEF")), 0);
    }

    #[test]
    fn a_dot_takes_a_class_per_colour_and_the_accent_otherwise() {
        assert_eq!(dot_class("#0078D4"), "colour-0078d4");
        assert_eq!(dot_class("tomato"), "colour-accent");
    }
}
