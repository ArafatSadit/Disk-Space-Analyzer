//! "Devices & Locations" start screen.

use crate::util::{default_path, fmt_size};
use crate::{start_scan, State, Ui};
use adw::prelude::*;
use gtk::{gio, glib};
use gtk4 as gtk;
use libadwaita as adw;
use std::path::PathBuf;
use std::rc::Rc;

struct Location {
    name: String,
    path: PathBuf,
    icon: gio::Icon,
}

fn locations() -> Vec<Location> {
    let mut v = vec![
        Location {
            name: "Home".into(),
            path: default_path(),
            icon: gio::ThemedIcon::new("user-home-symbolic").upcast(),
        },
        Location {
            name: "Computer".into(),
            path: PathBuf::from("/"),
            icon: gio::ThemedIcon::new("drive-harddisk-symbolic").upcast(),
        },
    ];
    let monitor = gio::VolumeMonitor::get();
    for m in monitor.mounts() {
        let Some(path) = m.root().path() else {
            continue;
        };
        if m.is_shadowed() || path == std::path::Path::new("/") || v.iter().any(|l| l.path == path) {
            continue;
        }
        v.push(Location {
            name: m.name().to_string(),
            path,
            icon: m.symbolic_icon(),
        });
    }
    v
}

pub fn refresh(state: &State, ui: &Rc<Ui>) {
    for r in ui.home_rows.borrow_mut().drain(..) {
        ui.home_group.remove(&r);
    }
    for loc in locations() {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&loc.name))
            .subtitle(glib::markup_escape_text(&loc.path.display().to_string()))
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_gicon(&loc.icon));

        let bar = gtk::ProgressBar::builder()
            .css_classes(["dsa-volume"])
            .hexpand(true)
            .halign(gtk::Align::Fill)
            .valign(gtk::Align::Center)
            .build();
        let label = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption", "numeric"])
            .build();
        let usage = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .width_request(230)
            .hexpand(false)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .build();
        usage.append(&label);
        usage.append(&bar);
        row.add_suffix(&usage);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

        {
            let file = gio::File::for_path(&loc.path);
            let (bar, label) = (bar.clone(), label.clone());
            glib::spawn_future_local(async move {
                if let Ok(info) = file
                    .query_filesystem_info_future("filesystem::size,filesystem::free", glib::Priority::DEFAULT)
                    .await
                {
                    let total = info.attribute_uint64("filesystem::size");
                    let free = info.attribute_uint64("filesystem::free");
                    if total > 0 {
                        let frac = (total.saturating_sub(free)) as f64 / total as f64;
                        bar.set_fraction(frac);
                        if frac > 0.95 {
                            bar.add_css_class("dsa-crit");
                        } else if frac > 0.85 {
                            bar.add_css_class("dsa-warn");
                        }
                        label.set_text(&format!("{} available of {}", fmt_size(free), fmt_size(total)));
                    }
                }
            });
        }

        let (state, ui2, path) = (Rc::clone(state), Rc::clone(ui), loc.path.clone());
        row.connect_activated(move |_| start_scan(&state, &ui2, path.clone()));
        ui.home_group.add(&row);
        ui.home_rows.borrow_mut().push(row);
    }
}
