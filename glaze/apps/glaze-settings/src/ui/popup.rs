//! A button with a menu to choose one of several things, as on a Mac. The menu
//! opens on the press with the current choice right over the button. Click an
//! item, or keep the button down, slide to one and let go.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib};

/// Height of a row, and what is around the text in it, as in `style.rs`.
pub const ROW: i32 = 28;
pub const PAD: i32 = 5;
pub const ROW_PAD: i32 = 6;
pub const CHECK: i32 = 20;
pub const BUTTON_PAD: i32 = 10;
/// Longer lists scroll below the button and can be searched.
const MOST: u32 = 12;
/// Held this long, letting go takes what is under the pointer.
const HOLD: Duration = Duration::from_millis(500);

type Picked = Rc<dyn Fn(&PopUp, u32)>;

struct Menu {
    popover: gtk::Popover,
    list: gtk::ListView,
    all: gtk::StringList,
    shown: gtk::SingleSelection,
    search: Option<gtk::SearchEntry>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PopUp {
        pub(super) label: gtk::Label,
        pub(super) labels: RefCell<Vec<String>>,
        pub(super) selected: Cell<u32>,
        pub(super) menu: RefCell<Option<Menu>>,
        /// Since when the button that opened it is down.
        pub(super) held: Cell<Option<Instant>>,
        pub(super) picked: RefCell<Vec<Picked>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PopUp {
        const NAME: &'static str = "GlazePopUp";
        type Type = super::PopUp;
        type ParentType = gtk::Button;
    }

    impl ObjectImpl for PopUp {
        fn dispose(&self) {
            if let Some(menu) = self.menu.take() {
                menu.popover.unparent();
            }
        }
    }

    impl WidgetImpl for PopUp {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some(menu) = &*self.menu.borrow() {
                menu.popover.present();
            }
        }
    }

    impl ButtonImpl for PopUp {
        fn clicked(&self) {
            // From the keyboard. The pointer opens it on the press.
            self.obj().open();
        }
    }
}

glib::wrapper! {
    pub struct PopUp(ObjectSubclass<imp::PopUp>)
        @extends gtk::Button, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

/// How far the menu is moved from below the button, so that the row of
/// `selected` lies over the text of a button `high`.
fn offset(selected: u32, high: i32) -> (i32, i32) {
    let x = BUTTON_PAD - (1 + PAD + ROW_PAD + CHECK);
    let y = -high + (high - ROW) / 2 - 1 - PAD - selected as i32 * ROW;
    (x, y)
}

/// Whether letting go of the button takes the item under the pointer. A quick
/// click only opens the menu.
fn takes(held: Duration, moved: bool) -> bool {
    moved || held >= HOLD
}

impl PopUp {
    pub fn new(labels: &[impl AsRef<str>], selected: u32) -> PopUp {
        let me: PopUp = glib::Object::new();
        let imp = me.imp();
        let labels: Vec<String> = labels.iter().map(|l| l.as_ref().to_owned()).collect();
        imp.labels.replace(labels);
        imp.label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        imp.label.set_max_width_chars(26);
        imp.label.set_xalign(1.0);
        imp.label.set_hexpand(true);
        let arrows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        arrows.add_css_class("fs-popup-arrows");
        arrows.set_valign(gtk::Align::Center);
        for name in ["pan-up-symbolic", "pan-down-symbolic"] {
            let arrow = gtk::Image::from_icon_name(name);
            arrow.set_pixel_size(9);
            arrow.set_vexpand(true);
            arrows.append(&arrow);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        row.append(&imp.label);
        row.append(&arrows);
        me.set_child(Some(&row));
        me.add_css_class("fs-popup");
        me.set_valign(gtk::Align::Center);
        // As wide as its text, whatever the row has room for.
        me.set_hexpand(false);
        me.set_halign(gtk::Align::End);
        me.update_property(&[gtk::accessible::Property::HasPopup(true)]);
        me.set_selected(selected);

        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = me.downgrade();
        press.connect_pressed(move |press, _, _, _| {
            let Some(me) = weak.upgrade() else { return };
            press.set_state(gtk::EventSequenceState::Claimed);
            me.imp().held.set(Some(Instant::now()));
            me.open();
        });
        let weak = me.downgrade();
        press.connect_released(move |_, _, _, _| {
            if let Some(me) = weak.upgrade() {
                me.imp().held.set(None);
            }
        });
        me.add_controller(press);
        me
    }

    pub fn selected(&self) -> u32 {
        self.imp().selected.get()
    }

    /// Show another choice. Nobody is told.
    pub fn set_selected(&self, index: u32) {
        let imp = self.imp();
        imp.selected.set(index);
        let labels = imp.labels.borrow();
        let text = labels.get(index as usize).map_or("", String::as_str);
        imp.label.set_text(text);
        let long = text.chars().count() > 26;
        imp.label.set_tooltip_text(long.then_some(text));
    }

    /// `f` runs when someone chose something else.
    pub fn connect_picked(&self, f: impl Fn(&PopUp, u32) + 'static) {
        self.imp().picked.borrow_mut().push(Rc::new(f));
    }

    fn pick(&self, index: u32) {
        if let Some(menu) = &*self.imp().menu.borrow() {
            menu.popover.popdown();
        }
        if index == self.selected() {
            return;
        }
        self.set_selected(index);
        let all = self.imp().picked.borrow().clone();
        all.iter().for_each(|f| f(self, index));
    }

    /// Take what is highlighted in the menu.
    fn take(&self) {
        if let Some(index) = self.highlighted() {
            self.pick(index);
        }
    }

    fn highlighted(&self) -> Option<u32> {
        let menu = self.imp().menu.borrow();
        let menu = menu.as_ref()?;
        let item = menu.shown.selected_item()?;
        (0..menu.all.n_items()).find(|i| menu.all.item(*i).as_ref() == Some(&item))
    }

    fn open(&self) {
        let imp = self.imp();
        if imp.menu.borrow().is_none() {
            let menu = self.menu();
            imp.menu.replace(Some(menu));
        }
        let menu = imp.menu.borrow();
        let Some(menu) = &*menu else { return };
        if menu.popover.is_visible() {
            return;
        }
        let selected = self.selected();
        let (x, y) = offset(selected, self.height());
        menu.popover
            .set_offset(x, if menu.search.is_some() { 4 } else { y });
        menu.list
            .set_width_request((self.width() - x - 2 * PAD - 2).max(120));
        self.add_css_class("fs-open");
        menu.popover.popup();
        let flags = gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT;
        if menu.shown.n_items() > selected {
            menu.list.scroll_to(selected, flags, None);
        }
        match &menu.search {
            Some(search) => search.grab_focus(),
            None => menu.list.grab_focus(),
        };
    }

    fn menu(&self) -> Menu {
        let labels = self.imp().labels.borrow();
        let strs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let all = gtk::StringList::new(&strs);
        let find = gtk::StringFilter::new(Some(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<gtk::Expression>,
            "string",
        )));
        let found = gtk::FilterListModel::new(Some(all.clone()), Some(find.clone()));
        let shown = gtk::SingleSelection::new(Some(found));

        let rows = gtk::SignalListItemFactory::new();
        rows.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_pixel_size(13);
            check.set_size_request(CHECK, -1);
            check.set_halign(gtk::Align::Start);
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.append(&check);
            row.append(&label);
            item.set_child(Some(&row));
        });
        let weak = self.downgrade();
        let source = all.clone();
        rows.connect_bind(move |_, item| {
            let (Some(me), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk::ListItem>())
            else {
                return;
            };
            let text = item.item().and_downcast::<gtk::StringObject>();
            let row = item.child();
            let check = row.as_ref().and_then(|r| r.first_child());
            let label = row.and_then(|r| r.last_child());
            if let (Some(text), Some(label)) = (&text, label.and_downcast::<gtk::Label>()) {
                label.set_text(&text.string());
            }
            if let Some(check) = check {
                let chosen = source.item(me.selected());
                check.set_opacity(f64::from(chosen.is_some() && chosen == item.item()));
            }
        });

        let list = gtk::ListView::new(Some(shown.clone()), Some(rows.clone()));
        list.set_single_click_activate(true);
        let weak = self.downgrade();
        list.connect_activate(move |_, _| {
            if let Some(me) = weak.upgrade() {
                me.take();
            }
        });
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_propagate_natural_width(true);
        scroll.set_max_content_height(MOST as i32 * ROW);
        scroll.set_child(Some(&list));
        let inside = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let search = (all.n_items() > MOST).then(|| {
            let entry = gtk::SearchEntry::new();
            entry.set_placeholder_text(Some("Search"));
            inside.append(&entry);
            entry.connect_search_changed(move |e| find.set_search(Some(&e.text())));
            let weak = self.downgrade();
            entry.connect_activate(move |_| {
                if let Some(me) = weak.upgrade() {
                    me.take();
                }
            });
            entry
        });
        inside.append(&scroll);

        let popover = gtk::Popover::new();
        popover.add_css_class("fs-menu");
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_halign(gtk::Align::Start);
        popover.set_child(Some(&inside));
        popover.set_parent(self);
        let weak = self.downgrade();
        let entry = search.clone();
        popover.connect_closed(move |_| {
            if let Some(me) = weak.upgrade() {
                me.remove_css_class("fs-open");
                me.imp().held.set(None);
            }
            if let Some(entry) = &entry {
                entry.set_text("");
            }
        });
        // The checks belong to what was chosen when it was last open.
        let view = list.clone();
        popover.connect_show(move |_| {
            view.set_factory(None::<&gtk::ListItemFactory>);
            view.set_factory(Some(&rows));
        });
        // The press was on the button, so no row gets a click from this.
        let let_go = gtk::EventControllerLegacy::new();
        let_go.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.downgrade();
        let_go.connect_event(move |_, event| {
            if event.event_type() == gdk::EventType::ButtonRelease {
                if let Some(me) = weak.upgrade() {
                    let held = me.imp().held.take().map(|since| since.elapsed());
                    let moved = me.highlighted() != Some(me.selected());
                    if held.is_some_and(|held| takes(held, moved)) {
                        me.take();
                    }
                }
            }
            glib::Propagation::Proceed
        });
        popover.add_controller(let_go);
        Menu {
            popover,
            list,
            all,
            shown,
            search,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_choice_lies_over_the_button() {
        for high in [28, 32] {
            for selected in 0..5 {
                let (_, y) = offset(selected, high);
                // From the top of the button to the middle of the chosen row.
                let middle = high + y + 1 + PAD + selected as i32 * ROW + ROW / 2;
                assert_eq!(middle, high / 2);
            }
        }
    }

    #[test]
    fn a_quick_click_only_opens_it() {
        assert!(!takes(Duration::from_millis(90), false));
        assert!(takes(Duration::from_millis(90), true));
        assert!(takes(Duration::from_millis(700), false));
    }
}
