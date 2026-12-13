use super::{popup_body, popup_button, popup_heading};
use crate::panel::i18n::{message as tr_format, text as tr};
use crate::panel::{keyboard_popover_toggle, popover, suppress_tooltip};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::Cell,
    collections::HashSet,
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

pub fn start(win: &gtk::Window, height: i32, (mode, show_disks): (usize, bool)) -> gtk::Button {
    let button = popup_button(None);
    button.add_css_class("memory");
    button.set_tooltip_text(Some(tr("memory-unavailable")));
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    content.set_halign(gtk::Align::Center);
    let icon = gtk::DrawingArea::new();
    let size = (height - 6).min(22);
    icon.set_content_width(size);
    icon.set_content_height(size);
    icon.set_valign(gtk::Align::Center);
    icon.set_draw_func(|icon, cr, width, height| {
        let color = icon.color();
        cr.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        cr.scale(f64::from(width) / 24.0, f64::from(height) / 24.0);
        cr.set_line_width(1.6);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.rectangle(5.0, 5.0, 14.0, 14.0);
        cr.rectangle(9.0, 9.0, 6.0, 6.0);
        for pin in [8.0, 12.0, 16.0] {
            for (start, end) in [(2.2, 5.0), (19.0, 21.8)] {
                cr.move_to(pin, start);
                cr.line_to(pin, end);
                cr.move_to(start, pin);
                cr.line_to(end, pin);
            }
        }
        let _ = cr.stroke();
    });
    let label = gtk::Label::new(Some("—"));
    label.set_visible(mode != 2);
    content.append(&icon);
    content.append(&label);
    button.set_child(Some(&content));

    let popup = popover(&button);
    popup.set_widget_name("labwc-monitor");
    suppress_tooltip(&button, &popup);
    let body = popup_body(&popup);
    body.set_size_request(255, -1);
    let heading = popup_heading(tr("system-load"));
    body.append(&heading);
    let cpu = text_row(&body);
    let ram = text_row(&body);
    let swap = text_row(&body);
    let disks = show_disks.then(|| {
        let heading = popup_heading(tr("disk-space"));
        body.append(&heading);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 5);
        let scroll = gtk::ScrolledWindow::builder()
            .max_content_height(180)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows)
            .build();
        body.append(&scroll);
        rows
    });
    let toggle = keyboard_popover_toggle(win, &popup);
    button.connect_clicked(move |_| toggle());

    let last_cpu = Cell::new(None);
    let weak_button = button.downgrade();
    let weak_popup = popup.downgrade();
    let idle_tick = Cell::new(true);
    let disk_refresh = Cell::new(None::<Instant>);
    let disk_pending = Rc::new(Cell::new(false));
    let update = move || {
        let (Some(button), Some(popup)) = (weak_button.upgrade(), weak_popup.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let open = popup.is_visible();
        if !open && mode != 1 {
            last_cpu.set(None);
        }
        if open || idle_tick.replace(!idle_tick.get()) {
            update_memory(&button, &label, [&ram, &swap], open, mode != 1);
        }
        if open || mode == 1 {
            let sample = cpu_sample();
            let percent = last_cpu.replace(sample).zip(sample).and_then(
                |((before_total, before_idle), (total, idle))| {
                    let total = total.checked_sub(before_total)?;
                    let idle = idle.checked_sub(before_idle)?;
                    (total > 0 && idle <= total).then(|| 1.0 - idle as f64 / total as f64)
                },
            );
            cpu.set_text(&percent.map_or_else(
                || {
                    if sample.is_some() {
                        tr("cpu-measuring")
                    } else {
                        tr("cpu-no-data")
                    }
                    .into()
                },
                |value| tr_format("cpu", &[("a1", format!("{:.0}", value * 100.0))]),
            ));
            if mode == 1 {
                let caption =
                    percent.map_or_else(|| "—".into(), |value| format!("{:.0}%", value * 100.0));
                if label.text() != caption {
                    label.set_text(&caption);
                }
            }
        }
        if open
            && let Some(disks) = &disks
            && !disk_pending.get()
            && disk_refresh
                .get()
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(5))
        {
            disk_pending.set(true);
            disk_refresh.set(Some(Instant::now()));
            let pending = disk_pending.clone();
            let disks = disks.downgrade();
            glib::spawn_future_local(async move {
                let data = gio::spawn_blocking(local_disks).await.unwrap_or_default();
                pending.set(false);
                if let Some(disks) = disks.upgrade() {
                    render_disks(&disks, &data);
                }
            });
        }
        glib::ControlFlow::Continue
    };
    let _ = update();
    let update = std::rc::Rc::new(update);
    popup.connect_show({
        let update = update.clone();
        move |_| {
            let _ = update();
        }
    });
    glib::timeout_add_local(Duration::from_secs(1), move || update());
    button
}

fn text_row(body: &gtk::Box) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    body.append(&label);
    label
}

fn mem_usage(info: &str, total_key: &str, available_key: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        info.lines().find_map(|line| {
            line.strip_prefix(name)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
    };
    let total = field(total_key)?;
    let used = total.checked_sub(field(available_key)?)?;
    Some((used, total))
}

fn update_memory(
    button: &gtk::Button,
    label: &gtk::Label,
    rows: [&gtk::Label; 2],
    open: bool,
    show_ram_value: bool,
) {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let memory = mem_usage(&info, "MemTotal:", "MemAvailable:").filter(|&(_, total)| total > 0);
    let (caption, tooltip) = if let Some((used, total)) = memory {
        let percent = (used * 100 + total / 2) / total;
        (
            format!("{percent}%"),
            tr_format(
                "used-mib-navailable-mib-ntotal-mib",
                &[
                    ("a1", format!("{}", used / 1024)),
                    ("a2", format!("{}", (total - used) / 1024)),
                    ("a3", format!("{}", total / 1024)),
                ],
            ),
        )
    } else {
        ("—".into(), tr("memory-unavailable").into())
    };
    if show_ram_value && label.text() != caption {
        label.set_text(&caption);
    }
    if button.tooltip_text().as_deref() != Some(tooltip.as_str()) {
        button.set_tooltip_text(Some(&tooltip));
        button.set_has_tooltip(!open);
    }
    if open {
        let swap = mem_usage(&info, "SwapTotal:", "SwapFree:");
        for (row, name, usage) in [(rows[0], tr("ram"), memory), (rows[1], tr("swap"), swap)] {
            let text = match usage {
                Some((_, 0)) => tr_format("disabled", &[("name", format!("{}", name))]),
                Some((used, total)) => tr_format(
                    "mib",
                    &[
                        ("name", format!("{}", name)),
                        ("a1", format!("{}", used / 1024)),
                        ("a2", format!("{}", total / 1024)),
                    ],
                ),
                None => tr_format("no-data", &[("name", format!("{}", name))]),
            };
            row.set_text(&text);
        }
    }
}

fn cpu_sample() -> Option<(u64, u64)> {
    use std::io::BufRead;
    let file = fs::File::open("/proc/stat").ok()?;
    let line = std::io::BufReader::new(file).lines().next()?.ok()?;
    let mut columns = line.split_whitespace();
    (columns.next()? == "cpu").then_some(())?;
    let counters = columns
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let idle = counters.get(3)? + counters.get(4).copied().unwrap_or_default();
    Some((counters.iter().sum(), idle))
}

struct Disk {
    mount: PathBuf,
    total: u64,
    available: u64,
}

fn mount_path(value: &str) -> PathBuf {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.as_bytes();
    while let Some((&first, rest)) = bytes.split_first() {
        match bytes.get(..4) {
            Some(br"\040") => decoded.push(b' '),
            Some(br"\011") => decoded.push(b'\t'),
            Some(br"\012") => decoded.push(b'\n'),
            Some(br"\134") => decoded.push(b'\\'),
            _ => {
                decoded.push(first);
                bytes = rest;
                continue;
            }
        }
        bytes = &bytes[4..];
    }
    OsString::from_vec(decoded).into()
}

fn local_disks() -> Vec<Disk> {
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut candidates = vec![(String::new(), PathBuf::from("/"))];
    for line in mounts.lines() {
        let Some((mount, fs)) = line.split_once(" - ") else {
            continue;
        };
        let mut fields = mount.split_whitespace().skip(2);
        let (Some(device), Some(path)) = (fields.next(), fields.nth(1)) else {
            continue;
        };
        let mut filesystem = fs.split_whitespace();
        let (Some(kind), Some(source)) = (filesystem.next(), filesystem.next()) else {
            continue;
        };
        if path == "/" {
            candidates[0].0 = device.to_owned();
        } else if (source.starts_with("/dev/") && !source.starts_with("/dev/loop")) || kind == "zfs"
        {
            candidates.push((device.to_owned(), mount_path(path)));
        }
    }
    candidates[1..].sort_by(|(_, left), (_, right)| left.cmp(right));
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter_map(|(dev, mount)| {
            if seen.contains(&dev) || !mount.is_dir() {
                return None;
            }
            let info = rustix::fs::statvfs(&mount).ok()?;
            let total = info.f_blocks.checked_mul(info.f_frsize)?;
            let free = info.f_bfree.checked_mul(info.f_frsize)?;
            let available = info.f_bavail.checked_mul(info.f_frsize)?;
            if total == 0 || free > total {
                return None;
            }
            seen.insert(dev);
            Some(Disk {
                mount,
                total,
                available,
            })
        })
        .collect()
}

fn render_disks(rows: &gtk::Box, disks: &[Disk]) {
    while let Some(child) = rows.first_child() {
        rows.remove(&child);
    }
    if disks.is_empty() {
        rows.append(&gtk::Label::new(Some(tr("disk-information-unavailable"))));
    }
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    for disk in disks {
        let path = disk.mount.to_string_lossy();
        let label = gtk::Label::new(Some(&path));
        label.set_xalign(0.0);
        label.set_max_width_chars(32);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_tooltip_text(Some(&path));
        rows.append(&label);
        text_row(rows).set_text(&tr_format(
            "of-gib-free",
            &[
                ("a1", format!("{:.1}", disk.available as f64 / GIB)),
                ("a2", format!("{:.1}", disk.total as f64 / GIB)),
            ],
        ));
    }
}
