use gtk4 as gtk;
use gtk4::prelude::*;

use glaze_common::config::KeyboardConfig;
use glaze_common::keyboard::{self, Keymap};

use crate::catalog::Page;
use crate::store::{value_of, Change, Doc};
use crate::ui::widgets::{self, Card, PageBuilder};
use crate::ui::App;

pub fn build(app: &App) -> gtk::Widget {
    let page = PageBuilder::new(app, Page::Keyboard);
    let card = Card::new("", None);
    let config = app.cfg().keyboard;
    let choices = keyboard::layouts();
    let system = Keymap::system();
    let system_layout = if system.is_supported() {
        system.clone()
    } else {
        Keymap::english_us()
    };
    let description = choices
        .iter()
        .find(|choice| {
            choice.layout == system_layout.layout && choice.variant == system_layout.variant
        })
        .map(|choice| choice.name.as_str())
        .unwrap_or(if matches!(system_layout.layout.as_str(), "" | "us") {
            "English (US)"
        } else {
            &system_layout.layout
        })
        .to_owned();
    let mut labels = vec![format!("{description} — System")];
    let mut layouts = vec![KeyboardConfig::default()];
    for choice in choices {
        let config = KeyboardConfig {
            layout: choice.layout,
            variant: choice.variant,
        };
        if config.layout == "custom" && !system.with_preference(&config).is_supported() {
            continue;
        }
        labels.push(choice.name);
        layouts.push(config);
    }
    let managed = if std::env::var_os("SWAYSOCK").is_some() {
        Some("Sway manages the keyboard layout in this session.")
    } else if crate::sysinfo::compositor_name() != "glaze-compositor" {
        Some("You can change the layout in a Glaze session.")
    } else if keyboard::session_overrides_layout() {
        Some("This session sets the keyboard layout.")
    } else {
        None
    };
    let available = config.layout.is_empty() || system.with_preference(&config).is_supported();
    let problem = (!available && managed.is_none())
        .then(|| format!("The saved layout is unavailable. Using {description}."));
    let selected = if managed.is_some() || !available {
        0
    } else if let Some(index) = layouts.iter().position(|layout| *layout == config) {
        index
    } else {
        labels.push(if config.variant.is_empty() {
            config.layout.clone()
        } else {
            format!("{} ({})", config.layout, config.variant)
        });
        layouts.push(config);
        layouts.len() - 1
    };
    let (row, layout) = widgets::dropdown(
        app,
        "keyboard.layout",
        &labels,
        selected,
        managed.or(problem.as_deref()),
        move |app, index| {
            if index == 0 {
                return app.remove(Doc::Main, "keyboard", "System keyboard layout");
            }
            let choice = &layouts[index];
            if !Keymap::system().with_preference(choice).is_supported() {
                return Err("This keyboard layout is unavailable.".into());
            }
            app.apply(
                vec![
                    Change::Set(
                        Doc::Main,
                        "keyboard.layout".into(),
                        value_of(&choice.layout),
                    ),
                    Change::Set(
                        Doc::Main,
                        "keyboard.variant".into(),
                        value_of(&choice.variant),
                    ),
                ],
                "Keyboard layout",
                false,
            )
        },
    );
    if problem.is_some() {
        let subtitle = row.sub.clone();
        layout.connect_picked(move |_, index| {
            if index != 0 {
                subtitle.set_visible(false);
            }
        });
    }
    layout.set_sensitive(managed.is_none());
    card.add(&row.root);

    let test = gtk::Entry::new();
    test.add_css_class("fs-keyboard-test");
    test.set_placeholder_text(Some("Type here"));
    let row = widgets::row(app, "keyboard.test", None, &test);
    row.line.set_orientation(gtk::Orientation::Vertical);
    row.line.set_spacing(6);
    card.add(&row.root);
    page.add(&card.frame);
    page.finish()
}
