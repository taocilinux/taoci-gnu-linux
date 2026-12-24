#!/usr/bin/env python3
"""Taoci Viewer patches on a rebranded Loupe 49.2 tree (rebrand-gnome.py run with old binary name set to a dummy)."""
import re
def sub(p, a, b, n=1):
    t = open(p).read(); assert a in t, (p, a); open(p, 'w').write(t.replace(a, b, n))
sub('src/application.rs', '''            // Force dark theme
            self.obj()
                .style_manager()
                .set_color_scheme(adw::ColorScheme::PreferDark);
''', '''            // Taoci: follow the system colour scheme (upstream forced dark) and load the Taoci theme
            crate::taoci_theme::init();
''')
open('src/taoci_theme.rs', 'w').write('''// Taoci GNU/Linux theme loader (libadwaita named-colour override, light/dark). GPL-3.0-or-later.
use crate::deps::*;
use adw::prelude::*;

pub fn init() {
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    let manager = adw::StyleManager::default();
    let dir = std::env::var("TAOCI_THEME_DIR").unwrap_or_else(|_| crate::config::THEMEDIR.to_string());

    if let Ok(force) = std::env::var("TAOCI_SCHEME") {
        manager.set_color_scheme(if force == "dark" { adw::ColorScheme::ForceDark } else { adw::ColorScheme::ForceLight });
    }

    let apply = {
        let provider = provider.clone();
        move |manager: &adw::StyleManager| {
            let file = if manager.is_dark() { "taoci-dark.css" } else { "taoci-light.css" };
            provider.load_from_path(format!("{dir}/{file}"));
        }
    };
    apply(&manager);
    manager.connect_dark_notify(move |m| apply(m));
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER);
    gtk::Settings::for_display(&display).set_gtk_icon_theme_name(Some("Taoci"));
}
''')
# The meson project name is the binary, gettext domain, help id and data directory; the crate keeps its name
sub('meson.build', "  'loupe',", "  'taoci-viewer',")
sub('src/meson.build', "'src' / rust_target / meson.project_name()", "'src' / rust_target / 'loupe'")
sub('src/meson.build', "  'LOCALEDIR': localedir,", "  'LOCALEDIR': localedir,\n  'THEMEDIR': pkgdatadir,")
sub('src/config.rs', 'const fn default_env', 'pub const THEMEDIR: &str = default_env(option_env!("THEMEDIR"), "/usr/share/taoci-viewer");\n\nconst fn default_env')
sub('src/lib.rs', 'textdomain("loupe"', 'textdomain("taoci-viewer"', -1)
sub('src/application.rs', '"help:loupe"', '"help:taoci-viewer"')
d = open('data/meson.build').read()
d += "\ninstall_data(['taoci-light.css', 'taoci-dark.css'], install_dir: get_option('prefix') / get_option('datadir') / 'taoci-viewer')\n"
open('data/meson.build', 'w').write(d)
t = open('data/org.taoci.Viewer.desktop.in.in').read().replace('Name=Image Viewer', 'Name=Taoci Viewer')
t = re.sub(r'Exec=loupe', 'Exec=taoci-viewer', t)
if 'StartupWMClass' not in t: t = t.replace('Type=Application', 'Type=Application\nStartupWMClass=@app_id@', 1)
t = t.replace('Categories=GNOME;GTK;', 'Categories=GTK;')
open('data/org.taoci.Viewer.desktop.in.in', 'w').write(t)
sub('src/lib.rs', 'pub mod config;', 'pub mod config;\npub mod taoci_theme;')
sub('src/about.rs', '.developer_name(gettext("The GNOME Project"))', '.developer_name("Taoci GNU/Linux")\n        .comments("Based on Loupe 49.2 by the GNOME Project.")')
sub('src/about.rs', '.version(config::VERSION)', '.version(format!("{}-taoci1", config::VERSION))')
