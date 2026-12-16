//! Block motion: how event blocks leave, arrive and glide when a refill
//! rebuilds them. One spring per refill moves all three, the spring a
//! dropped card settles with; between refills nothing runs.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{graphene, gsk};
use mailrs_domain::calendar::Occurrence;
use mailrs_domain::{AccountId, EpochMillis};

use super::block::EventKey;

/// More blocks than this coming or going at once, as after a first sync
/// or a large calendar turned on, redraw at once.
const MOST_FADING: usize = 8;
/// The size a leaving block shrinks to and an arriving one grows from.
const FADED_SCALE: f32 = 0.95;

/// A block as a container draws it now.
pub struct Drawn {
    occurrence: Occurrence,
    widget: gtk::Widget,
    rect: Option<graphene::Rect>,
}

/// The motion of one container's blocks, from one refill to the next.
#[derive(Default)]
pub struct Motion {
    /// The spring's value: 0 at the refill, 1 once everything landed.
    progress: Cell<f32>,
    /// Old blocks still drawn, each at the rect it was drawn at.
    leaving: RefCell<Vec<(gtk::Widget, graphene::Rect)>>,
    /// New blocks fading in.
    arriving: RefCell<Vec<gtk::Widget>>,
    /// New blocks that continue old ones, from the old one's rect.
    gliding: RefCell<Vec<(gtk::Widget, graphene::Rect)>>,
    /// `None` whenever nothing moves.
    spring: RefCell<Option<adw::SpringAnimation>>,
}

/// Who `o`'s block is: its account, calendar, event and start, except a
/// changed occurrence, which continues the occurrence of its series it
/// replaces.
fn who(o: &Occurrence) -> (AccountId, &str, &str, EpochMillis) {
    let calendar = o.event.calendar.as_str();
    match (&o.event.series, o.event.original_start) {
        (Some(series), Some(original)) => (o.account_id, calendar, series.as_str(), original),
        _ => (o.account_id, calendar, o.event.id.as_str(), o.start),
    }
}

/// The blocks a container shows now and where each is drawn, for the
/// next refill's motion to start from.
pub fn drawn(
    owner: &impl IsA<gtk::Widget>,
    blocks: &[(EventKey, Occurrence, gtk::Widget)],
) -> Vec<Drawn> {
    blocks
        .iter()
        .map(|(_, o, widget)| Drawn {
            occurrence: o.clone(),
            widget: widget.clone(),
            // A block not drawn yet has nowhere to glide or fade from.
            rect: if widget.is_drawable() {
                widget.compute_bounds(owner)
            } else {
                None
            }
            .filter(|r| r.width() > 0.0 && r.height() > 0.0),
        })
        .collect()
}

/// For each of `new`, the one of `old` whose block it continues. Three
/// passes, each old block used once: the same event at the same start,
/// so a deleted occurrence leaves its siblings alone; then the same
/// event, for a move, a shifted series or the pieces of a split event in
/// order; then the same calendar, times and title, for a provider that
/// names a new event itself, as Graph does.
fn pair(old: &[&Occurrence], new: &[&Occurrence]) -> Vec<Option<usize>> {
    // shortcut: quadratic in one page's blocks (a few hundred at most), index by key if a page ever holds thousands.
    let passes: [fn(&Occurrence, &Occurrence) -> bool; 3] = [
        |a, b| who(a) == who(b),
        |a, b| {
            let (a, b) = (who(a), who(b));
            (a.0, a.1, a.2) == (b.0, b.1, b.2)
        },
        |a, b| {
            a.account_id == b.account_id
                && a.event.calendar == b.event.calendar
                && (a.start, a.end) == (b.start, b.end)
                && a.event.title == b.event.title
        },
    ];
    let mut taken = vec![false; old.len()];
    let mut found = vec![None; new.len()];
    for same in passes {
        for (n, wanted) in new.iter().enumerate() {
            if found[n].is_some() {
                continue;
            }
            found[n] = (0..old.len()).find(|&o| !taken[o] && same(old[o], wanted));
            if let Some(o) = found[n] {
                taken[o] = true;
            }
        }
    }
    found
}

/// Whether a refill moves its blocks: only on the days shown before,
/// only when something came, went or changed its time, and only for a
/// few blocks coming or going.
fn animates(same_days: bool, fading: usize, retimed: bool) -> bool {
    same_days && (fading > 0 || retimed) && fading <= MOST_FADING
}

/// Takes a leaving block out of reach while it fades: no pointer, focus
/// or screen reader. Tooltips come from the pointer's pick, which a
/// block taking no pointer drops out of.
fn leave(widget: &gtk::Widget) {
    widget.set_can_target(false);
    widget.set_can_focus(false);
    widget.update_state(&[gtk::accessible::State::Hidden(true)]);
}

/// Allocates `child` at `rect`, drawn at `scale` about its centre. At 1
/// this is the containers' own `allocate_at`.
fn place(child: &gtk::Widget, rect: graphene::Rect, scale: f32, baseline: i32) {
    let (w, h) = (rect.width(), rect.height());
    let corner = graphene::Point::new(
        rect.x() + w * (1.0 - scale) / 2.0,
        rect.y() + h * (1.0 - scale) / 2.0,
    );
    let mut transform = gsk::Transform::new().translate(&corner);
    if scale != 1.0 {
        transform = transform.scale(scale, scale);
    }
    child.allocate(
        w.round().max(0.0) as i32,
        h.round().max(0.0) as i32,
        baseline,
        Some(transform),
    );
}

fn lerp(from: &graphene::Rect, to: &graphene::Rect, t: f32) -> graphene::Rect {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    graphene::Rect::new(
        mix(from.x(), to.x()),
        mix(from.y(), to.y()),
        mix(from.width(), to.width()),
        mix(from.height(), to.height()),
    )
}

fn grown(t: f32) -> f32 {
    FADED_SCALE + (1.0 - FADED_SCALE) * t.clamp(0.0, 1.0)
}

impl Motion {
    /// Ends the motion where it was going: leaving blocks go, arriving
    /// ones show in full, gliding ones take their own place at the next
    /// allocation. Only `start`, the spring's end and a container's
    /// `dispose` call it, none of which needs that allocation queued; a
    /// new caller mid-motion would, or blocks stay where it left them.
    pub fn finish(&self) {
        if let Some(spring) = self.spring.take() {
            // libadwaita keeps a playing animation alive after its last handle goes.
            spring.pause();
        }
        // shortcut: Undo inside a fade drops the fading copy and fades a new one in from nothing, reuse the leaving widget if that shows on the desktop.
        for (widget, _) in self.leaving.take() {
            if widget.parent().is_some() {
                widget.unparent();
            }
        }
        for widget in self.arriving.take() {
            widget.set_opacity(1.0);
        }
        self.gliding.take();
    }

    /// Moves `owner`'s blocks from `before`, as drawn, to `after`, just
    /// built, and unparents each of `removed` that does not stay to leave.
    /// Nothing moves while the desktop asks for no animation or reduced
    /// motion, the setting the mail list follows too.
    pub fn start(
        self: &Rc<Self>,
        owner: &gtk::Widget,
        same_days: bool,
        before: Vec<Drawn>,
        after: &[(EventKey, Occurrence, gtk::Widget)],
        removed: Vec<gtk::Widget>,
    ) {
        self.finish();
        let old: Vec<&Occurrence> = before.iter().map(|d| &d.occurrence).collect();
        let new: Vec<&Occurrence> = after.iter().map(|(_, o, _)| o).collect();
        let mut continued = vec![false; before.len()];
        let (mut gliding, mut arriving, mut retimed) = (Vec::new(), Vec::new(), false);
        for (n, found) in pair(&old, &new).into_iter().enumerate() {
            let widget = after[n].2.clone();
            match found {
                Some(o) => {
                    continued[o] = true;
                    retimed |= (old[o].start, old[o].end) != (new[n].start, new[n].end);
                    if let Some(rect) = before[o].rect {
                        gliding.push((widget, rect));
                    }
                }
                None => arriving.push(widget),
            }
        }
        let leaving: Vec<(gtk::Widget, graphene::Rect)> = before
            .iter()
            .zip(&continued)
            // A block with the focus goes at once, so the focus moves as it always has.
            .filter(|(d, kept)| !**kept && !d.widget.is_focus())
            .filter_map(|(d, _)| Some((d.widget.clone(), d.rect?)))
            .collect();
        let animate = animates(same_days, leaving.len() + arriving.len(), retimed)
            && crate::ui::animations_on();
        for widget in removed {
            let stays = animate && leaving.iter().any(|(w, _)| *w == widget);
            if !stays && widget.parent().is_some() {
                widget.unparent();
            }
        }
        if !animate {
            return;
        }
        for (widget, _) in &leaving {
            leave(widget);
        }
        self.progress.set(0.0);
        self.leaving.replace(leaving);
        self.arriving.replace(arriving);
        self.gliding.replace(gliding);
        self.fade();
        let (motion, container) = (Rc::downgrade(self), owner.downgrade());
        let target = adw::CallbackAnimationTarget::new(move |value| {
            let (Some(motion), Some(container)) = (motion.upgrade(), container.upgrade()) else {
                return;
            };
            motion.progress.set(value as f32);
            motion.fade();
            container.queue_allocate();
        });
        let spring = adw::SpringAnimation::builder()
            .widget(owner)
            .value_from(0.0)
            .value_to(1.0)
            // The spring a dropped card settles with, and the carousel's.
            .spring_params(&adw::SpringParams::new(1.0, 1.0, 400.0))
            .target(&target)
            .build();
        let motion = Rc::downgrade(self);
        spring.connect_done(move |_| {
            if let Some(motion) = motion.upgrade() {
                motion.finish();
            }
        });
        self.spring.replace(Some(spring.clone()));
        // Last, with no borrow held: with `owner` unmapped, libadwaita
        // ends the spring inside `play`, and `done` runs `finish` before
        // `play` returns.
        spring.play();
    }

    /// Each fading block's opacity for the spring's value now.
    fn fade(&self) {
        let t = f64::from(self.progress.get().clamp(0.0, 1.0));
        for widget in self.arriving.borrow().iter() {
            widget.set_opacity(t);
        }
        for (widget, _) in self.leaving.borrow().iter() {
            widget.set_opacity(1.0 - t);
        }
    }

    /// Allocates `child` at `(x, y, w, h)`, or on its way there while a
    /// motion runs. A size below zero, as in a page narrower than its
    /// gutter, allocates as zero, the way `allocate_at` does.
    pub fn allocate(&self, child: &gtk::Widget, (x, y, w, h): (f32, f32, f32, f32), baseline: i32) {
        let rect = graphene::Rect::new(x, y, w.max(0.0), h.max(0.0));
        let (rect, scale) = if self.spring.borrow().is_none() {
            (rect, 1.0)
        } else {
            let t = self.progress.get();
            let from = self
                .gliding
                .borrow()
                .iter()
                .find(|(w, _)| w == child)
                .map(|(_, r)| *r);
            match from {
                Some(from) => (lerp(&from, &rect, t), 1.0),
                None if self.arriving.borrow().iter().any(|w| w == child) => (rect, grown(t)),
                None => (rect, 1.0),
            }
        };
        place(child, rect, scale, baseline);
    }

    /// Allocates the leaving blocks where they were drawn, shrinking.
    pub fn allocate_leaving(&self, baseline: i32) {
        let scale = 1.0 - (1.0 - FADED_SCALE) * self.progress.get().clamp(0.0, 1.0);
        for (widget, rect) in self.leaving.borrow().iter() {
            place(widget, *rect, scale, baseline);
        }
    }

    /// Whether a block is still leaving, for a container to keep its room.
    pub fn is_leaving(&self) -> bool {
        !self.leaving.borrow().is_empty()
    }

    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.spring.borrow().is_none()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mailrs_domain::calendar::Event;

    use super::*;

    fn at(id: &str, start: EpochMillis) -> Occurrence {
        Occurrence {
            account_id: 1,
            event: Arc::new(Event {
                id: id.into(),
                calendar: "c".into(),
                title: "Standup".into(),
                start,
                end: start + 60,
                ..Default::default()
            }),
            start,
            end: start + 60,
        }
    }

    #[test]
    fn a_moved_event_continues_its_block() {
        assert_eq!(pair(&[&at("a", 0)], &[&at("a", 600)]), [Some(0)]);
    }

    #[test]
    fn deleting_one_occurrence_leaves_the_others_on_their_own_blocks() {
        let (first, second, third) = (at("s", 0), at("s", 100), at("s", 200));
        assert_eq!(
            pair(&[&first, &second, &third], &[&first, &third]),
            [Some(0), Some(2)]
        );
    }

    #[test]
    fn a_new_event_continues_nothing() {
        assert_eq!(
            pair(&[&at("a", 0)], &[&at("a", 0), &at("b", 0)]),
            [Some(0), None]
        );
    }

    #[test]
    fn the_pieces_of_an_event_across_midnight_pair_in_order() {
        let piece = at("a", 0);
        assert_eq!(
            pair(&[&piece, &piece], &[&piece, &piece]),
            [Some(0), Some(1)]
        );
    }

    #[test]
    fn a_changed_occurrence_continues_the_occurrence_it_replaces() {
        let mut changed = at("s_100", 150);
        let event = Arc::make_mut(&mut changed.event);
        event.series = Some("s".into());
        event.original_start = Some(100);
        assert_eq!(
            pair(&[&at("s", 0), &at("s", 100)], &[&at("s", 0), &changed]),
            [Some(0), Some(1)]
        );
    }

    #[test]
    fn an_event_its_provider_renamed_continues_its_block() {
        assert_eq!(pair(&[&at("pmlocal", 0)], &[&at("AAMk", 0)]), [Some(0)]);
    }

    #[test]
    fn motion_runs_for_a_few_changes_on_the_same_days_only() {
        assert!(!animates(false, 1, true), "a first draw or another page");
        assert!(!animates(true, 0, false), "nothing changed");
        assert!(!animates(true, MOST_FADING + 1, false), "a bulk change");
        assert!(animates(true, 1, false), "one delete");
        assert!(animates(true, 0, true), "one move");
    }
}
