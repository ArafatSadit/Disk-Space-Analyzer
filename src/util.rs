use crate::scanner::VolumeInfo;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};
use std::sync::Once;

pub fn default_path() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut u = 0;
    while val >= 999.95 && u + 1 < UNITS.len() {
        val /= 1000.0;
        u += 1;
    }
    format!("{val:.1} {}", UNITS[u])
}

pub fn fmt_rel_date(ts: i64) -> String {
    let (Ok(now), Ok(dt)) = (glib::DateTime::now_local(), glib::DateTime::from_unix_local(ts)) else {
        return String::new();
    };
    let diff_secs = now.to_unix() - ts;
    if diff_secs < 0 || (now.year() == dt.year() && now.day_of_year() == dt.day_of_year()) {
        return "Today".into();
    }
    let days = diff_secs / 86_400;
    if days == 0 {
        "Today".into()
    } else if days == 1 {
        "1 day".into()
    } else if days < 30 {
        format!("{days} days")
    } else if days < 60 {
        "1 month".into()
    } else if days < 365 {
        format!("{} months", days / 30)
    } else if days < 730 {
        "1 year".into()
    } else {
        format!("{} years", days / 365)
    }
}

pub fn pretty_fs(t: &str) -> String {
    match t {
        "btrfs" => "Btrfs".into(),
        "xfs" => "XFS".into(),
        "zfs" => "ZFS".into(),
        "ntfs" | "ntfs3" => "NTFS".into(),
        "exfat" => "exFAT".into(),
        "vfat" => "FAT".into(),
        "fuseblk" => "FUSE".into(),
        other => other.to_string(),
    }
}

/// Filesystems that can share extents between files (reflinks, snapshots).
pub fn sharing_note(fs: &str) -> Option<String> {
    matches!(fs, "btrfs" | "zfs" | "bcachefs" | "xfs").then(|| {
        format!(
            "{} can share data between files (reflinks, snapshots), so some space may be counted more than once.",
            pretty_fs(fs)
        )
    })
}

pub fn query_volume(path: &Path) -> Option<VolumeInfo> {
    let info = gio::File::for_path(path)
        .query_filesystem_info("filesystem::size,filesystem::free,filesystem::type", gio::Cancellable::NONE)
        .ok()?;
    let total = info.attribute_uint64("filesystem::size");
    if total == 0 {
        return None;
    }
    Some(VolumeInfo {
        total,
        free: info.attribute_uint64("filesystem::free"),
        fs_type: info.attribute_string("filesystem::type").map(|s| s.to_string()).unwrap_or_default(),
    })
}

pub fn set_font_scale(percent: u32) {
    thread_local! {
        static SCALE_PROVIDER: gtk::CssProvider = {
            let p = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&display, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            }
            p
        };
    }
    SCALE_PROVIDER.with(|p| {
        p.load_from_string(&format!("window {{ font-size: {}%; }}", percent));
    });
}

pub fn install_css() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(include_str!("style.css"));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    });
}
