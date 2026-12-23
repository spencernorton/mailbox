//! Motion in the thread list. A conversation leaving keeps its space on
//! the row under it, the gap's owner, which closes it while a picture of
//! what left fades. The store changes at once; only the drawing catches
//! up.
//!
//! The space is the margin of the owner's tile, the list item widget GTK
//! wraps the row in, so the list's own layout carries every row below.
//! Only rows a person removes move (`ThreadList::retain`): a listing that
//! lands through `set_rows` changes at once and ends a glide it cuts into.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{glib, graphene};

use super::{Row, ThreadList};
use crate::ui::thread_row::{Ghost, Piece, ThreadRow};
use mailrs_client::diff::Splice;

pub(super) const MOTION_MS: u32 = 180;
/// More rows than this leaving at once just change.
pub(super) const MOST: usize = 12;

/// The space a run of rows that left keeps open on the row under it.
struct Gap {
    owner: glib::Object,
    height: f64,
    pieces: Rc<[Piece]>,
}

/// The gaps closing now, and how much of them is still left, from 1 to 0.
#[derive(Default)]
pub(super) struct Motion {
    gaps: Vec<Gap>,
    left: f64,
    animation: Option<adw::TimedAnimation>,
}

impl Motion {
    pub(super) fn idle(&self) -> bool {
        self.gaps.is_empty()
    }

    /// Gives the tile of `row` the part of its gap still open and the
    /// pictures that fade in it; any other row is dressed plain.
    pub(super) fn dress(&self, row: &ThreadRow) {
        // GTK binds a tile it has just made before putting it in the list.
        // Taking that tile here would take GTK's only reference to it and
        // free it on the way out, and a new tile has no gap to shed.
        if row.root().is_none() {
            return;
        }
        let Some(tile) = row.parent() else { return };
        let object = row.item().and_then(|item| item.item());
        let gap = self
            .gaps
            .iter()
            .find(|gap| object.as_ref() == Some(&gap.owner));
        let margin = gap.map_or(0.0, |gap| (gap.height * self.left).round());
        tile.set_margin_top(margin as i32);
        row.set_ghost(
            gap.filter(|gap| margin > 0.0 && !gap.pieces.is_empty())
                .map(|gap| Ghost {
                    pieces: Rc::clone(&gap.pieces),
                    gap: margin as f32,
                    opacity: self.left as f32,
                }),
        );
    }
}

/// Each run of consecutive leaving positions as its first position and
/// the position of the row under it, the gap's owner, all in the old list
/// of `len` rows. `leaving` is sorted.
pub(super) fn runs(leaving: &[usize], len: usize) -> Vec<(usize, usize)> {
    leaving
        .chunk_by(|a, b| a + 1 == *b)
        .filter_map(|run| {
            let under = run[run.len() - 1] + 1;
            // shortcut: a run at the end of the list closes at once (rows above jump when scrolled to the end), give the row above a bottom gap if that shows.
            (under < len).then_some((run[0], under))
        })
        .collect()
}

/// Names the row GTK holds still through the next change: the first whole
/// one on screen that `stays`, a position in the rows held now. What the
/// person reads then keeps its place when a row above it comes or goes.
/// Left to itself GTK holds the row selected last, or one that depends on
/// how the person scrolled there, and the list jumps by the row that left.
///
/// The row at `filled` leaves and the rows below come up to it. It is held
/// itself, since GTK puts the next row in its place. Nothing is held while
/// GTK has yet to bring the row at `coming` into view.
pub(super) fn hold(
    list: &ThreadList,
    filled: Option<usize>,
    coming: Option<usize>,
    stays: impl Fn(usize) -> bool,
) {
    let page = list.scroller.vadjustment().page_size() as f32;
    let mut shown: Vec<(usize, f32, f32)> = list
        .made
        .borrow()
        .iter()
        .filter_map(|row| row.upgrade())
        .filter(|row| row.is_mapped())
        .filter_map(|row| {
            let bounds = row.parent()?.compute_bounds(&list.view)?;
            let (top, bottom) = (bounds.y(), bounds.y() + bounds.height());
            (bottom > 0.0).then_some((row.position()? as usize, top, bottom))
        })
        .collect();
    shown.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (mut opens, mut held, mut in_view) = (None, None, coming.is_none());
    for (at, top, bottom) in shown {
        let (whole, stays) = (top >= 0.0 && bottom <= page, stays(at));
        if !stays {
            opens.get_or_insert(top >= 0.0);
        }
        // The row under a run that leaves opens its gap, which closes
        // upward, so it is not the one to hold. A run the top edge cuts
        // off opens none.
        let comes_up = stays && opens.take().unwrap_or(false);
        in_view |= coming == Some(at) && (whole || comes_up);
        if held.is_none() && whole && !comes_up && (stays || filled == Some(at)) {
            held = Some(at);
        }
    }
    if let Some(at) = held.filter(|_| in_view) {
        list.view
            .scroll_to(at as u32, gtk::ListScrollFlags::NONE, None);
    }
}

/// The motion for removing the rows at `leaving` (sorted positions in
/// `old`) with `splice`, whose new objects are `added`. Read before the
/// splice, while the tiles still show the old rows. `None` lands the
/// change still.
pub(super) fn plan(
    list: &ThreadList,
    old: &[Row],
    leaving: &[usize],
    splice: &Splice,
    added: &[glib::BoxedAnyObject],
) -> Option<Motion> {
    // The gaps lean on list item margins and on drawing outside the tile,
    // which only GTK 4.22 was seen to allow.
    if leaving.is_empty()
        || gtk::minor_version() < 22
        || !crate::ui::animations_on()
        || !list.view.is_mapped()
        || list.rows.borrow().is_empty()
    {
        return None;
    }
    // GTK keeps the focus and anchor rows unmapped with stale bounds.
    let shown: HashMap<usize, (gtk::Widget, graphene::Rect)> = list
        .made
        .borrow()
        .iter()
        .filter_map(|row| row.upgrade())
        .filter(|row| row.is_mapped())
        .filter_map(|row| {
            let tile = row.parent()?;
            let bounds = tile.compute_bounds(&list.view)?;
            Some((row.position()? as usize, (tile, bounds)))
        })
        .collect();
    if leaving.iter().filter(|at| shown.contains_key(at)).count() > MOST {
        return None;
    }
    // The object a staying row of the old list has once the splice is in.
    let start = splice.position as usize;
    let after = |at: usize| -> Option<glib::Object> {
        if (start..start + splice.removed as usize).contains(&at) {
            added
                .iter()
                .find(|object| Rc::ptr_eq(&object.borrow::<Row>(), &old[at]))
                .map(|object| object.clone().upcast())
        } else {
            list.store.item(at as u32)
        }
    };
    let mut gaps = Vec::new();
    for (first, under) in runs(leaving, old.len()) {
        let (Some((first_tile, first_bounds)), Some((_, under_bounds))) =
            (shown.get(&first), shown.get(&under))
        else {
            continue;
        };
        // A run the top edge cuts off closes at once: a gap there would
        // scroll the rows on screen up by the part out of sight.
        if first_bounds.y() < 0.0 {
            continue;
        }
        let Some(owner) = after(under) else { continue };
        // A run whose first row still owns a closing gap takes that in.
        // shortcut: the pictures fading in a gap folded this way vanish and leave its space blank while it closes, carry them into the new run if that blink shows.
        let lead = first_tile.margin_top() as f32;
        let height = f64::from(under_bounds.y() - first_bounds.y() + lead);
        let pieces = (first..under)
            .filter_map(|at| shown.get(&at))
            .map(|(tile, bounds)| Piece {
                image: gtk::WidgetPaintable::new(Some(tile)).current_image(),
                at: graphene::Rect::new(
                    0.0,
                    bounds.y() - first_bounds.y() + lead,
                    bounds.width(),
                    bounds.height(),
                ),
            })
            .collect();
        if height > 0.0 {
            gaps.push(Gap {
                owner,
                height,
                pieces,
            });
        }
    }
    // A gap still closing goes on from where it is. One whose owner
    // leaves is already inside its run's height, since tops are read on
    // screen.
    for gap in &list.motion.borrow().gaps {
        let Some(at) = list.store.find(&gap.owner).map(|at| at as usize) else {
            continue;
        };
        if leaving.binary_search(&at).is_ok() {
            continue;
        }
        let Some((tile, _)) = shown.get(&at) else {
            continue;
        };
        let Some(owner) = after(at) else { continue };
        let height = f64::from(tile.margin_top());
        if height > 0.0 && !gaps.iter().any(|new| new.owner == owner) {
            // shortcut: a carried gap closes without its picture, carry the pieces if that blink shows.
            gaps.push(Gap {
                owner,
                height,
                pieces: Rc::from([]),
            });
        }
    }
    (!gaps.is_empty()).then(|| Motion {
        gaps,
        left: 1.0,
        animation: None,
    })
}

/// Puts `next` in place of the motion playing, which stops where it is,
/// and says whether the rows need dressing again: `false` when nothing
/// moved and nothing will.
pub(super) fn swap(motion: &RefCell<Motion>, next: Option<Motion>) -> bool {
    if next.is_none() && motion.borrow().idle() {
        return false;
    }
    let playing = motion.borrow_mut().animation.take();
    // Pausing sends no last value and no `done`.
    if let Some(animation) = playing {
        animation.pause();
    }
    motion.replace(next.unwrap_or_default());
    true
}

/// Dresses every row from the motion and closes its gaps.
pub(super) fn play(list: &ThreadList) {
    dress_all(&list.motion, &list.made);
    if list.motion.borrow().idle() {
        return;
    }
    let (motion, made) = (Rc::downgrade(&list.motion), Rc::downgrade(&list.made));
    let target = adw::CallbackAnimationTarget::new(move |value| {
        let (Some(motion), Some(made)) = (motion.upgrade(), made.upgrade()) else {
            return;
        };
        motion.borrow_mut().left = value;
        dress_all(&motion, &made);
    });
    let animation = adw::TimedAnimation::builder()
        .widget(&list.view)
        .value_from(1.0)
        .value_to(0.0)
        .duration(MOTION_MS)
        .easing(adw::Easing::EaseOutCubic)
        .target(&target)
        .build();
    let (motion, made) = (Rc::downgrade(&list.motion), Rc::downgrade(&list.made));
    let pointed = Rc::clone(&list.pointed);
    // libadwaita skips a playing animation when the view unmaps, which
    // ends here too.
    animation.connect_done(move |done| {
        let (Some(motion), Some(made)) = (motion.upgrade(), made.upgrade()) else {
            return;
        };
        if motion.borrow().animation.as_ref() != Some(done) {
            return;
        }
        motion.replace(Motion::default());
        dress_all(&motion, &made);
        // Another row may have stopped under a pointer that rests.
        pointed.look_again();
    });
    list.motion.borrow_mut().animation = Some(animation.clone());
    // Playing sets the first value at once, and finishes at once when the
    // view cannot animate, so no borrow is held here.
    animation.play();
}

fn dress_all(motion: &RefCell<Motion>, made: &RefCell<Vec<glib::WeakRef<ThreadRow>>>) {
    let motion = motion.borrow();
    for row in made.borrow().iter().filter_map(|row| row.upgrade()) {
        motion.dress(&row);
    }
}

#[cfg(test)]
mod tests {
    use super::runs;

    #[test]
    fn runs_end_at_the_next_row_that_stays() {
        assert_eq!(runs(&[1, 2, 5], 7), [(1, 3), (5, 6)]);
        assert_eq!(runs(&[5, 6], 7), []);
        assert_eq!(runs(&[], 3), []);
    }

    #[test]
    fn a_run_at_the_end_has_no_owner_but_the_others_keep_theirs() {
        assert_eq!(runs(&[0, 3, 4], 5), [(0, 1)]);
        assert_eq!(runs(&[0], 1), []);
    }
}
