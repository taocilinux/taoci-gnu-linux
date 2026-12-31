//! Lock screen: the screen itself fills the page. Things on it are moved and
//! pulled larger, and a click brings up their settings from below.
//! Everything is saved at once, like the rest of Settings.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glaze_common::config::{
    LockAccent, LockBackground, LockClock, LockFormat, LockPosition, LOCK_CLOCK_SIZES,
    LOCK_TEXT_MAX,
};
use glaze_common::wallpaper::{self, Orientation};
use glaze_design::ColorScheme;
use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, glib};

use super::wallpaper::{load_thumb, pick_image};
use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::stage::{self, Made, Part, Stage};
use crate::ui::widgets::{self, Card};
use crate::ui::App;

const TILE_W: i32 = 150;
const TILE_H: i32 = 94;
/// How many added photos are kept.
const PHOTOS: usize = 12;

/// `new` first, without a second copy of it.
fn with_photo(photos: &[PathBuf], new: &Path) -> Vec<PathBuf> {
    let others = photos.iter().filter(|p| *p != new).cloned();
    let mut all: Vec<PathBuf> = std::iter::once(new.to_path_buf()).chain(others).collect();
    all.truncate(PHOTOS);
    all
}

/// Pick a file, use it and offer it from then on.
fn add_photo(app: &App) {
    pick_image(app, "Choose a lock screen picture", |a, path| {
        let Some(path) = path else { return };
        let photos = with_photo(&a.cfg().lock.photos, &path);
        let mut changes = use_picture(LockBackground::Custom, Some(&path));
        changes.push(Change::Set(
            Doc::Main,
            "lock.photos".into(),
            value_of(&photos),
        ));
        if a.apply(changes, "Lock screen picture", false).is_ok() {
            a.rebuild(Some("lock.wallpaper"));
        }
    });
}

fn use_picture(background: LockBackground, file: Option<&Path>) -> Vec<Change> {
    let mut changes = vec![Change::Set(
        Doc::Main,
        "lock.background".into(),
        value_of(&background),
    )];
    if let Some(file) = file {
        changes.push(Change::Set(
            Doc::Main,
            "lock.wallpaper".into(),
            file.display().to_string().into(),
        ));
    }
    changes
}

/// A picture with its name below it.
fn tile(title: &str, inside: &impl IsA<gtk::Widget>) -> gtk::Button {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("fs-thumb-frame");
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.set_size_request(TILE_W, TILE_H);
    frame.append(inside);
    let name = gtk::Label::new(Some(title));
    name.add_css_class("fs-tile-sub");
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name.set_max_width_chars(1);
    name.set_hexpand(true);
    let all = gtk::Box::new(gtk::Orientation::Vertical, 6);
    all.append(&frame);
    all.append(&name);
    let button = gtk::Button::new();
    button.add_css_class("fs-tile");
    button.set_child(Some(&all));
    button.set_tooltip_text(Some(title));
    button.update_property(&[gtk::accessible::Property::Label(title)]);
    button
}

fn thumb() -> gtk::Picture {
    let picture = gtk::Picture::new();
    picture.set_size_request(TILE_W, TILE_H);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.add_css_class("fs-thumb");
    picture
}

/// A titled line of tiles that scrolls sideways when it is too long.
fn shelf(title: &str, tiles: &[gtk::Button]) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    line.set_halign(gtk::Align::Start);
    // Room for the ring around the picked one.
    line.set_margin_start(4);
    line.set_margin_end(4);
    line.set_margin_bottom(8);
    tiles.iter().for_each(|t| line.append(t));
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    scroller.set_child(Some(&line));
    let name = gtk::Label::new(Some(title));
    name.add_css_class("fs-row-title");
    name.set_xalign(0.0);
    name.set_margin_start(4);
    name.set_accessible_role(gtk::AccessibleRole::Heading);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
    root.add_css_class("fs-row");
    root.append(&name);
    root.append(&scroller);
    root
}

/// Every picture the lock screen can have, the way System Settings on a Mac
/// shows its wallpapers.
fn gallery(app: &App) -> Card {
    let cfg = app.cfg();
    let lock = &cfg.lock;
    let dirs = wallpaper::search_dirs();
    let all: Rc<RefCell<Vec<glib::WeakRef<gtk::Button>>>> = Rc::default();
    let found = wallpaper::load_manifest(&dirs);
    let hills = found.as_ref().and_then(|(dir, manifest)| {
        let v = manifest
            .set("paper-hills")?
            .pick(ColorScheme::Dark, Orientation::Landscape)?;
        Some(dir.join(&v.file))
    });
    let make = |title: &str, shows: Option<PathBuf>, sets: LockBackground| {
        let picture = thumb();
        let file = (sets == LockBackground::Custom)
            .then(|| shows.clone())
            .flatten();
        if let Some(path) = shows {
            load_thumb(app, path, &picture);
        }
        let button = tile(title, &picture);
        let used = match lock.background {
            // The login screen's own picture is this one in the clay colours.
            LockBackground::Glaze => file.is_some() && file == hills,
            background => background == sets && (file.is_none() || file == lock.wallpaper),
        };
        if used {
            button.add_css_class("fs-selected");
        }
        all.borrow_mut().push(button.downgrade());
        let (a, all) = (app.clone(), all.clone());
        button.connect_clicked(move |me| {
            let changes = use_picture(sets, file.as_deref());
            if a.apply(changes, "Lock screen picture", false).is_err() {
                return;
            }
            for other in all.borrow().iter().filter_map(|b| b.upgrade()) {
                if &other == me {
                    other.add_css_class("fs-selected");
                } else {
                    other.remove_css_class("fs-selected");
                }
            }
        });
        button
    };

    let desktop = wallpaper::resolve(&cfg, cfg.appearance.scheme, Orientation::Landscape, &dirs);
    let mut bundled = Vec::new();
    if let Some((dir, manifest)) = &found {
        for set in &manifest.sets {
            // The clock is light, so the dark ones suit it.
            if let Some(v) = set.pick(ColorScheme::Dark, Orientation::Landscape) {
                let file = dir.join(&v.file);
                bundled.push((set.title.clone(), file));
            }
        }
    }
    let first = make("Same as desktop", desktop, LockBackground::Desktop);
    let wallpapers: Vec<gtk::Button> = std::iter::once(first)
        .chain(
            bundled
                .iter()
                .map(|(title, file)| make(title, Some(file.clone()), LockBackground::Custom)),
        )
        .collect();

    let plus = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let sign = gtk::Image::from_icon_name("list-add-symbolic");
    sign.set_pixel_size(24);
    sign.set_vexpand(true);
    plus.append(&sign);
    let add = tile("Add photo…", &plus);
    let a = app.clone();
    add.connect_clicked(move |_| add_photo(&a));
    // One set by hand in the file belongs here too.
    let mut photos = lock.photos.clone();
    if let Some(own) = &lock.wallpaper {
        if !photos.contains(own) && !bundled.iter().any(|(_, f)| f == own) {
            photos.insert(0, own.clone());
        }
    }
    let mut yours = vec![add.clone()];
    for photo in photos.iter().filter(|p| p.is_file()) {
        let name = photo.file_stem().unwrap_or_default().to_string_lossy();
        yours.push(make(&name, Some(photo.clone()), LockBackground::Custom));
    }

    let card = Card::new("Picture", None);
    let row = shelf("Wallpapers", &wallpapers);
    let picked = all
        .borrow()
        .iter()
        .filter_map(|b| b.upgrade())
        .find(|b| b.has_css_class("fs-selected"));
    app.register(
        "lock.background",
        &row,
        picked.as_ref().unwrap_or(&wallpapers[0]),
    );
    card.add(&row);
    let row = shelf("Your photos", &yours);
    app.register("lock.wallpaper", &row, &add);
    card.add(&row);
    card
}

/// Colours that read on a dimmed picture. The first is the default.
const INKS: [(&str, &str); 7] = [
    ("Warm white", "#F3EFE6"),
    ("Sand", "#E8D5A9"),
    ("Clay", "#F0A98C"),
    ("Rose", "#F2B8C6"),
    ("Sky", "#A9D2F0"),
    ("Mint", "#A8E0C4"),
    ("Lilac", "#CDBDF2"),
];

/// Colour of the clock and what stands with it.
fn inks(app: &App) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let picker = gtk::ColorDialogButton::new(Some(
        gtk::ColorDialog::builder()
            .with_alpha(false)
            .title("Clock colour")
            .build(),
    ));
    picker.add_css_class("fs-colour-picker");
    picker.set_tooltip_text(Some("Another colour"));
    picker.update_property(&[gtk::accessible::Property::Label("Another clock colour")]);
    let mut dots = Vec::new();
    for (name, hex) in INKS {
        let dot = gtk::Button::new();
        dot.add_css_class("fs-swatch");
        dot.set_valign(gtk::Align::Center);
        let css = gtk::CssProvider::new();
        css.load_from_string(&format!(
            "button {{ background-color: {hex}; background-image: none; }}"
        ));
        #[allow(deprecated)]
        dot.style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 20);
        dot.set_tooltip_text(Some(name));
        dot.update_property(&[gtk::accessible::Property::Label(name)]);
        let a = app.clone();
        dot.connect_clicked(move |_| {
            let _ = if hex == INKS[0].1 {
                a.remove(Doc::Main, "lock.clock_color", "Clock colour")
            } else {
                a.set(Doc::Main, "lock.clock_color", hex.into(), "Clock colour")
            };
        });
        line.append(&dot);
        dots.push((dot, hex));
    }
    line.append(&picker);
    let weak = picker.downgrade();
    let sync = move |a: &App| {
        let Some(picker) = weak.upgrade() else { return };
        let now = a.cfg().lock.clock_color;
        let now = now.as_deref().unwrap_or(INKS[0].1);
        for (dot, hex) in &dots {
            if now.eq_ignore_ascii_case(hex) {
                dot.add_css_class("fs-selected");
            } else {
                dot.remove_css_class("fs-selected");
            }
        }
        let was = a.building.replace(true);
        picker.set_rgba(&gdk::RGBA::parse(now).unwrap_or(gdk::RGBA::WHITE));
        a.building.set(was);
    };
    sync(app);
    app.on_change.borrow_mut().push(Box::new(sync));
    let a = app.clone();
    picker.connect_rgba_notify(move |p| {
        if a.building.get() {
            return;
        }
        let part = |v: f32| (v * 255.0).round() as u8;
        let c = p.rgba();
        let hex = glaze_design::Color::rgb(part(c.red()), part(c.green()), part(c.blue())).to_hex();
        let _ = a.set(Doc::Main, "lock.clock_color", hex.into(), "Clock colour");
    });
    line
}

/// Put what was moved by hand back on its side.
fn put_back() -> Vec<Change> {
    ["lock.clock_at", "lock.sheet_at"]
        .map(|key| Change::Remove(Doc::Main, key.into()))
        .into()
}

fn clock_card(app: &App, stage: &Stage) -> Card {
    let lock = app.cfg().lock;
    let card = Card::new("Clock", None);
    card.add(
        &widgets::enum_choice(
            app,
            "lock.clock",
            Doc::Main,
            "lock.clock",
            &[
                (LockClock::Serif, "Serif"),
                (LockClock::Sans, "Sans"),
                (LockClock::Hidden, "Hidden"),
            ],
            lock.clock,
            Some("Uses the taskbar's 12 or 24 hour setting."),
        )
        .root,
    );
    let formats = [
        (LockFormat::Line, "Line"),
        (LockFormat::Wide, "Wide"),
        (LockFormat::Tall, "Tall"),
        (LockFormat::Stacked, "Stacked"),
    ];
    let at = move |format| {
        let mut all = formats.iter();
        all.position(|(f, _)| *f == format).unwrap_or(0)
    };
    let (switch, buttons) =
        widgets::segmented(&formats.map(|(_, name)| name), at(lock.clock_format));
    for (i, button) in buttons.iter().enumerate() {
        let a = app.clone();
        button.connect_toggled(move |b| {
            let format = formats[i].0;
            if b.is_active() && !a.building.get() && a.cfg().lock.clock_format != format {
                let _ = a.set(
                    Doc::Main,
                    "lock.clock_format",
                    value_of(&format),
                    "Clock format",
                );
            }
        });
    }
    let row = widgets::row(app, "lock.clock_format", None, &switch);
    app.register("lock.clock_format", &row.root, &buttons[0]);
    card.add(&row.root);
    let weak: Vec<_> = buttons.iter().map(|b| b.downgrade()).collect();
    // The clock's corner changes it too.
    app.on_change.borrow_mut().push(Box::new(move |a| {
        let i = at(a.cfg().lock.clock_format);
        if let Some(b) = weak[i].upgrade().filter(|b| !b.is_active()) {
            let was = a.building.replace(true);
            b.set_active(true);
            a.building.set(was);
        }
    }));
    card.add(&widgets::row(app, "lock.clock_color", None, &inks(app)).root);

    let (least, most) = LOCK_CLOCK_SIZES;
    let (row, scale) = widgets::slider(
        app,
        "lock.clock_size",
        least,
        most,
        0.01,
        lock.clock_size,
        None,
        |v| format!("{:.0}%", v * 100.0),
        |a, v| {
            if a.cfg().lock.clock_size == v {
                return Ok(());
            }
            a.set(Doc::Main, "lock.clock_size", v.into(), "Clock size")
        },
    );
    let (a, weak) = (app.clone(), stage.downgrade());
    scale.connect_value_changed(move |s| {
        // Don't wait for it to be saved.
        if let Some(stage) = weak.upgrade().filter(|_| !a.building.get()) {
            let v = (s.value() * 100.0).round() / 100.0;
            stage.try_out(|c| c.lock.clock_size = v);
        }
    });
    let weak = scale.downgrade();
    app.on_change.borrow_mut().push(Box::new(move |a| {
        if let Some(scale) = weak.upgrade() {
            let was = a.building.replace(true);
            scale.set_value(a.cfg().lock.clock_size);
            a.building.set(was);
        }
    }));
    card.add(&row.root);

    let sides = [
        (LockPosition::Left, "Left"),
        (LockPosition::Center, "Centre"),
        (LockPosition::Right, "Right"),
    ];
    let row = widgets::choice(
        app,
        "lock.position",
        &sides.map(|(_, name)| name),
        sides
            .iter()
            .position(|(p, _)| *p == lock.position)
            .unwrap_or(0),
        Some("Moves the clock and the login together."),
        move |a, i| {
            let mut changes = put_back();
            changes.push(Change::Set(
                Doc::Main,
                "lock.position".into(),
                value_of(&sides[i].0),
            ));
            a.apply(changes, "Lock screen position", false)
        },
    );
    let moved = |a: &App| {
        let lock = a.cfg().lock;
        lock.clock_at.is_some() || lock.sheet_at.is_some()
    };
    let back = widgets::reset_button(app, moved(app), |a| {
        let _ = a.apply(put_back(), "Lock screen position", false);
    });
    back.set_tooltip_text(Some("Undo what was moved by hand"));
    back.set_valign(gtk::Align::Center);
    row.line.append(&back);
    let weak = back.downgrade();
    app.on_change.borrow_mut().push(Box::new(move |a| {
        if let Some(back) = weak.upgrade() {
            back.set_visible(moved(a));
        }
    }));
    card.add(&row.root);
    card
}

fn text_card(app: &App, stage: &Stage) -> Card {
    let lock = app.cfg().lock;
    let card = Card::new("Date and text", None);
    card.add(
        &widgets::switch(
            app,
            "lock.show_date",
            Doc::Main,
            "lock.show_date",
            lock.show_date,
            None,
        )
        .root,
    );
    let (row, entry) = widgets::entry(
        app,
        "lock.text",
        &lock.text,
        "Nothing",
        Some("A line below the clock. Anyone who sees the screen can read it."),
        |_| Ok(()),
        |a, text| {
            a.set(
                Doc::Main,
                "lock.text",
                text.trim().into(),
                "Lock screen text",
            )
        },
    );
    entry.set_max_length(LOCK_TEXT_MAX as i32);
    entry.set_width_chars(26);
    let (a, weak) = (app.clone(), stage.downgrade());
    entry.connect_changed(move |e| {
        if let Some(stage) = weak.upgrade().filter(|_| !a.building.get()) {
            stage.try_out(|c| c.lock.text = e.text().to_string());
        }
    });
    app.register("lock.text", &row.root, &entry);
    card.add(&row.root);
    card
}

fn sheet_card(app: &App) -> Card {
    let lock = app.cfg().lock;
    let card = Card::new("Password", None);
    card.add(
        &widgets::enum_choice(
            app,
            "lock.sheet",
            Doc::Main,
            "lock.sheet",
            &[(ColorScheme::Dark, "Dark"), (ColorScheme::Light, "Light")],
            lock.sheet,
            None,
        )
        .root,
    );
    card.add(
        &widgets::switch(
            app,
            "lock.match_picture",
            Doc::Main,
            "lock.match_picture",
            lock.match_picture,
            Some("Colours the password field and its button like the picture."),
        )
        .root,
    );
    let accent = widgets::enum_choice(
        app,
        "lock.accent",
        Doc::Main,
        "lock.accent",
        &[
            (LockAccent::Terracotta, "Terracotta"),
            (LockAccent::Desktop, "Same as desktop"),
        ],
        lock.accent,
        None,
    )
    .root;
    accent.set_sensitive(!lock.match_picture);
    let weak = accent.downgrade();
    app.on_change.borrow_mut().push(Box::new(move |a| {
        if let Some(accent) = weak.upgrade() {
            accent.set_sensitive(!a.cfg().lock.match_picture);
        }
    }));
    card.add(&accent);
    card
}

const PARTS: [Part; 3] = [Part::Clock, Part::Text, Part::Sheet];

/// Save what was done on the stage, in one step to undo.
fn save(app: &App, made: Made) {
    let lock = app.cfg().lock;
    let mut changes = Vec::new();
    let mut label = "";
    let mut set = |key: &str, value, name| {
        changes.push(Change::Set(Doc::Main, key.into(), value));
        label = name;
    };
    for (key, at, was, name) in [
        ("lock.sheet_at", made.sheet_at, lock.sheet_at, "Login moved"),
        ("lock.clock_at", made.clock_at, lock.clock_at, "Clock moved"),
    ] {
        if let Some(at) = at.filter(|_| at != was) {
            set(key, value_of(&at), name);
        }
    }
    if made.size != lock.clock_size {
        set("lock.clock_size", made.size.into(), "Clock size");
    }
    if made.format != lock.clock_format {
        set("lock.clock_format", value_of(&made.format), "Clock format");
    }
    if !changes.is_empty() {
        let _ = app.apply(changes, label, false);
    }
}

/// The cards in the order of `PARTS`, and the pictures after them.
const PICTURE: usize = PARTS.len();

pub fn build(app: &App) -> gtk::Widget {
    let stage = stage::follow(app);
    stage.add_css_class("fs-page");
    let a = app.clone();
    stage.connect_change(move |change| save(&a, change));

    // One card at a time comes up from below, the one of what was clicked.
    let cards = [
        clock_card(app, &stage),
        text_card(app, &stage),
        sheet_card(app),
        gallery(app),
    ];
    let stack = gtk::Stack::new();
    stack.set_vhomogeneous(false);
    stack.set_interpolate_size(true);
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(160);
    // Shown while they are down, so that a search always turns the page.
    let nothing = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stack.add_child(&nothing);
    for card in &cards {
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("fs-sheet-close");
        close.set_valign(gtk::Align::Center);
        close.set_tooltip_text(Some("Close"));
        close.update_property(&[gtk::accessible::Property::Label("Close")]);
        let weak = stage.downgrade();
        close.connect_clicked(move |_| {
            if let Some(stage) = weak.upgrade() {
                stage.raise(false, None);
                stage.grab_focus();
            }
        });
        card.heading.append(&close);
        stack.add_child(&card.frame);
    }
    let frames: Rc<[gtk::Box]> = cards.map(|c| c.frame).into();
    let sheet = gtk::ScrolledWindow::new();
    sheet.add_css_class("fs-sheet");
    sheet.set_overflow(gtk::Overflow::Hidden);
    sheet.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sheet.set_propagate_natural_height(true);
    sheet.set_min_content_height(80);
    sheet.set_child(Some(&stack));
    app.register_scroller(Page::LockScreen, &sheet);

    let picture = gtk::Button::with_label("Picture");
    picture.add_css_class("fs-stage-tool");
    stage.furnish(&picture, &sheet);

    let (weak, all) = (stage.downgrade(), frames.clone());
    stack.connect_visible_child_notify(move |s| {
        let shown = s.visible_child();
        let i = all
            .iter()
            .position(|f| Some(f.upcast_ref()) == shown.as_ref());
        if let Some((stage, i)) = weak.upgrade().zip(i) {
            let part = PARTS.get(i).copied();
            // The pictures are looked at in focus.
            stage.mark(part.unwrap_or(Part::Clock));
            stage.raise(true, part);
        }
    });
    let weak = stack.downgrade();
    stage.connect_down(move || {
        if let Some(stack) = weak.upgrade() {
            stack.set_visible_child(&nothing);
        }
    });
    let open = {
        let (stage, stack) = (stage.downgrade(), stack.downgrade());
        move |i: Option<usize>| {
            let Some((stage, stack)) = stage.upgrade().zip(stack.upgrade()) else {
                return;
            };
            match i {
                Some(i) => {
                    stack.set_visible_child(&frames[i]);
                    // It may still be the one shown, on its way down.
                    stage.raise(true, PARTS.get(i).copied());
                }
                None => stage.raise(false, None),
            }
        }
    };
    let show = open.clone();
    stage.connect_pick(move |part| {
        show(part.and_then(|part| PARTS.iter().position(|p| *p == part)))
    });
    picture.connect_clicked(move |_| open(Some(PICTURE)));
    let keys = gtk::EventControllerKey::new();
    let weak = stage.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
        Some(stage) if key == gdk::Key::Escape => {
            stage.raise(false, None);
            stage.grab_focus();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    sheet.add_controller(keys);
    stage.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_added_photo_comes_first_and_only_once() {
        let of = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let photos = of(&["/a.png", "/b.png"]);
        assert_eq!(
            with_photo(&photos, Path::new("/b.png")),
            of(&["/b.png", "/a.png"])
        );
        let many: Vec<PathBuf> = (0..PHOTOS).map(|i| format!("/{i}.png").into()).collect();
        let kept = with_photo(&many, Path::new("/new.png"));
        assert_eq!(kept.len(), PHOTOS);
        assert_eq!(kept[0], Path::new("/new.png"));
    }
}
