// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! GTK4 / libadwaita window for scanning cards with mtgcat.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gdk;
use gtk::gio;
use gtk::glib;

use crate::devices::{self, Device};
use crate::events::{apply_event, resolve_set, running_total, CardRow};
use crate::preview::{fetch_snapshot, free_local_port};
use crate::scan::{apply_focus, data_update, ScanMsg, ScanSession};
use crate::settings::{focus_cli, ScanSettings};
use crate::yaml::{load_yaml, save_yaml};
use crate::APP_SCAN_ID;

struct Ui {
    window: adw::ApplicationWindow,
    device: gtk::DropDown,
    devices: RefCell<Vec<Device>>,
    focus_mode: gtk::DropDown,
    focus_value: gtk::SpinButton,
    method: gtk::DropDown,
    reader: gtk::DropDown,
    set: gtk::CheckButton,
    link: gtk::CheckButton,
    price: gtk::CheckButton,
    unique: gtk::CheckButton,
    max_cards: gtk::SpinButton,
    size: gtk::Entry,
    exposure: gtk::Entry,
    pixel_format: gtk::DropDown,
    price_source: gtk::DropDown,
    hires: gtk::DropDown,
    votes: gtk::SpinButton,
    min_score: gtk::SpinButton,
    timeout: gtk::SpinButton,
    once: gtk::CheckButton,
    include_price_preview: gtk::CheckButton,
    no_save_scans: gtk::CheckButton,
    output: gtk::Entry,
    preview: gtk::Picture,
    preview_status: gtk::Label,
    cards: gtk::ListBox,
    total: gtk::Label,
    log: gtk::TextView,
    start_btn: gtk::Button,
    stop_btn: gtk::Button,
    candidates: gtk::DropDown,
    resolve_btn: gtk::Button,
    session: RefCell<Option<ScanSession>>,
    rows: RefCell<Vec<CardRow>>,
    selected: RefCell<Option<usize>>,
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_SCAN_ID).build();
    app.connect_activate(build);
    app.run()
}

fn build(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("mtgcat")
        .default_width(1180)
        .default_height(760)
        .build();

    let header = adw::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_text(Some("Open YAML"));
    let save_btn = gtk::Button::from_icon_name("document-save-symbolic");
    save_btn.set_tooltip_text(Some("Save YAML"));
    let about_btn = gtk::Button::from_icon_name("help-about-symbolic");
    header.pack_start(&open_btn);
    header.pack_start(&save_btn);
    header.pack_end(&about_btn);

    let device = gtk::DropDown::from_strings(&["(scanning devices…)"]);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some("Refresh cameras"));
    let focus_mode = gtk::DropDown::from_strings(&["sweep", "auto", "fixed"]);
    let focus_value = gtk::SpinButton::with_range(0.0, 250.0, 5.0);
    focus_value.set_value(30.0);
    let apply_focus_btn = gtk::Button::with_label("Apply focus");
    let method = gtk::DropDown::from_strings(&["text", "both", "image"]);
    let reader = gtk::DropDown::from_strings(&["auto", "tesseract", "vlm"]);
    let set = gtk::CheckButton::with_label("Set / collector number");
    set.set_active(true);
    let link = gtk::CheckButton::with_label("Scryfall link");
    link.set_active(true);
    let price = gtk::CheckButton::with_label("Price");
    price.set_active(true);
    let unique = gtk::CheckButton::with_label("Unique cards");
    unique.set_active(true);
    let max_cards = gtk::SpinButton::with_range(1.0, 12.0, 1.0);
    max_cards.set_value(1.0);
    let size = gtk::Entry::builder().text("1920x1080").build();
    let exposure = gtk::Entry::builder().text("auto").build();
    let pixel_format = gtk::DropDown::from_strings(&["auto", "mjpg", "yuyv"]);
    let price_source = gtk::DropDown::from_strings(&["auto", "local", "api"]);
    let hires = gtk::DropDown::from_strings(&["auto", "off"]);
    let votes = gtk::SpinButton::with_range(1.0, 10.0, 1.0);
    votes.set_value(3.0);
    let min_score = gtk::SpinButton::with_range(0.5, 1.0, 0.01);
    min_score.set_digits(2);
    min_score.set_value(0.85);
    let timeout = gtk::SpinButton::with_range(0.0, 600.0, 1.0);
    let once = gtk::CheckButton::with_label("Stop after first card");
    let include_price_preview = gtk::CheckButton::with_label("Price on preview");
    include_price_preview.set_active(true);
    let no_save_scans = gtk::CheckButton::with_label("Do not save scan JPEGs");
    let output = gtk::Entry::builder().text("cards.yaml").hexpand(true).build();
    let data_btn = gtk::Button::with_label("Update card data");

    let start_btn = gtk::Button::with_label("Start scanning");
    start_btn.add_css_class("suggested-action");
    let stop_btn = gtk::Button::with_label("Stop");
    stop_btn.set_sensitive(false);

    let preview = gtk::Picture::new();
    preview.set_hexpand(true);
    preview.set_vexpand(true);
    preview.set_content_fit(gtk::ContentFit::Contain);
    let preview_status = gtk::Label::new(Some("Preview idle"));
    preview_status.add_css_class("dim-label");

    let cards = gtk::ListBox::new();
    cards.set_selection_mode(gtk::SelectionMode::Single);
    let cards_scroll = gtk::ScrolledWindow::builder().child(&cards).vexpand(true).min_content_width(340).build();
    let total = gtk::Label::new(Some("Total: $0.00"));
    total.set_xalign(0.0);
    total.add_css_class("title-3");

    let candidates = gtk::DropDown::from_strings(&["(no ambiguous set)"]);
    let resolve_btn = gtk::Button::with_label("Use this printing");
    resolve_btn.set_sensitive(false);

    let log = gtk::TextView::new();
    log.set_editable(false);
    log.set_monospace(true);
    log.set_wrap_mode(gtk::WrapMode::WordChar);
    let log_scroll = gtk::ScrolledWindow::builder().child(&log).min_content_height(140).vexpand(false).build();

    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.set_margin_top(10);
    left.set_margin_bottom(10);
    left.set_margin_start(10);
    left.set_margin_end(6);
    left.set_width_request(280);
    left.append(&gtk::Label::builder().label("Camera").xalign(0.0).css_classes(["heading"]).build());
    let dev_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    device.set_hexpand(true);
    dev_row.append(&device);
    dev_row.append(&refresh);
    left.append(&dev_row);
    left.append(&labeled("Focus", &focus_mode));
    left.append(&labeled("Focus value", &focus_value));
    left.append(&apply_focus_btn);
    left.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    left.append(&gtk::Label::builder().label("Recognition").xalign(0.0).css_classes(["heading"]).build());
    left.append(&labeled("Method", &method));
    left.append(&labeled("Reader", &reader));
    left.append(&set);
    left.append(&link);
    left.append(&price);
    left.append(&unique);
    left.append(&labeled("Max cards", &max_cards));
    let advanced = gtk::Expander::builder().label("More options").build();
    let adv = gtk::Box::new(gtk::Orientation::Vertical, 6);
    adv.append(&labeled("Size", &size));
    adv.append(&labeled("Exposure", &exposure));
    adv.append(&labeled("Pixel format", &pixel_format));
    adv.append(&labeled("Price source", &price_source));
    adv.append(&labeled("Hi-res still", &hires));
    adv.append(&labeled("Votes", &votes));
    adv.append(&labeled("Min score", &min_score));
    adv.append(&labeled("Timeout (s)", &timeout));
    adv.append(&once);
    adv.append(&include_price_preview);
    adv.append(&no_save_scans);
    advanced.set_child(Some(&adv));
    left.append(&advanced);
    left.append(&gtk::Label::builder().label("YAML output").xalign(0.0).build());
    left.append(&output);
    left.append(&data_btn);
    let run_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    start_btn.set_hexpand(true);
    stop_btn.set_hexpand(true);
    run_row.append(&start_btn);
    run_row.append(&stop_btn);
    left.append(&run_row);

    let mid = gtk::Box::new(gtk::Orientation::Vertical, 6);
    mid.set_margin_top(10);
    mid.set_margin_bottom(10);
    mid.set_hexpand(true);
    mid.append(&preview);
    mid.append(&preview_status);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 6);
    right.set_margin_top(10);
    right.set_margin_bottom(10);
    right.set_margin_start(6);
    right.set_margin_end(10);
    right.append(&gtk::Label::builder().label("Scanned cards").xalign(0.0).css_classes(["heading"]).build());
    right.append(&cards_scroll);
    right.append(&total);
    right.append(&gtk::Label::builder().label("Ambiguous set").xalign(0.0).build());
    right.append(&candidates);
    right.append(&resolve_btn);

    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&left);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&mid);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&right);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&body);
    root.append(&log_scroll);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&root));
    window.set_content(Some(&toolbar));

    let ui = Rc::new(Ui {
        window: window.clone(),
        device,
        devices: RefCell::new(Vec::new()),
        focus_mode,
        focus_value,
        method,
        reader,
        set,
        link,
        price,
        unique,
        max_cards,
        size,
        exposure,
        pixel_format,
        price_source,
        hires,
        votes,
        min_score,
        timeout,
        once,
        include_price_preview,
        no_save_scans,
        output,
        preview,
        preview_status,
        cards: cards.clone(),
        total,
        log,
        start_btn: start_btn.clone(),
        stop_btn: stop_btn.clone(),
        candidates,
        resolve_btn: resolve_btn.clone(),
        session: RefCell::new(None),
        rows: RefCell::new(Vec::new()),
        selected: RefCell::new(None),
    });

    refresh_devices(&ui);

    {
        let ui = ui.clone();
        refresh.connect_clicked(move |_| refresh_devices(&ui));
    }
    {
        let ui = ui.clone();
        apply_focus_btn.connect_clicked(move |_| {
            let settings = read_settings(&ui);
            match apply_focus(&settings.device, &settings.focus) {
                Ok(t) => append_log(&ui, t.trim()),
                Err(e) => append_log(&ui, &format!("focus: {e:#}")),
            }
        });
    }
    {
        let ui = ui.clone();
        data_btn.connect_clicked(move |_| {
            append_log(&ui, "Updating card data…");
            match data_update() {
                Ok(t) => append_log(&ui, t.trim()),
                Err(e) => append_log(&ui, &format!("data update: {e:#}")),
            }
        });
    }
    {
        let ui = ui.clone();
        start_btn.connect_clicked(move |_| start_scan(&ui));
    }
    {
        let ui = ui.clone();
        stop_btn.connect_clicked(move |_| stop_scan(&ui));
    }
    {
        let ui = ui.clone();
        open_btn.connect_clicked(move |_| open_yaml(&ui));
    }
    {
        let ui = ui.clone();
        save_btn.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::new();
            dialog.set_title("Save YAML");
            dialog.set_initial_name(Some("cards.yaml"));
            let window = ui.window.clone();
            dialog.save(Some(&window), None::<&gio::Cancellable>, {
                let ui = ui.clone();
                move |res| {
                    if let Ok(file) = res {
                        if let Some(path) = file.path() {
                            ui.output.set_text(&path.display().to_string());
                            match save_current(&ui) {
                                Ok(()) => append_log(&ui, &format!("Saved {}", path.display())),
                                Err(e) => append_log(&ui, &format!("save: {e:#}")),
                            }
                        }
                    }
                }
            });
        });
    }
    {
        let ui = ui.clone();
        resolve_btn.connect_clicked(move |_| resolve_selected(&ui));
    }
    {
        let ui = ui.clone();
        cards.connect_row_selected(move |_, row| {
            let idx = row.map(|r| r.index() as usize);
            *ui.selected.borrow_mut() = idx;
            fill_candidates(&ui);
        });
    }
    {
        let ui = ui.clone();
        about_btn.connect_clicked(move |_| show_about(&ui.window, "mtgcat"));
    }
    {
        let ui = ui.clone();
        window.connect_close_request(move |_| {
            stop_scan(&ui);
            glib::Propagation::Proceed
        });
    }

    let tick = ui.clone();
    glib::timeout_add_local(Duration::from_millis(120), move || {
        pump(&tick);
        glib::ControlFlow::Continue
    });

    if let Ok(path) = std::env::var("MTGCAT_GUI_OPEN") {
        let p = std::path::PathBuf::from(path);
        if p.exists() {
            load_into(&ui, &p);
        }
    }

    window.present();
}

fn labeled(text: &str, child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let l = gtk::Label::builder().label(text).xalign(0.0).build();
    l.add_css_class("dim-label");
    b.append(&l);
    b.append(child);
    b
}

fn dropdown_text(d: &gtk::DropDown) -> String {
    d.selected_item()
        .and_then(|o| o.downcast::<gtk::StringObject>().ok())
        .map(|s| s.string().to_string())
        .unwrap_or_default()
}

fn refresh_devices(ui: &Ui) {
    let devs = devices::list_devices();
    let labels: Vec<&str> = devs.iter().map(|d| d.label.as_str()).collect();
    ui.device.set_model(Some(&gtk::StringList::new(&labels)));
    let default = devices::default_device(&devs);
    if let Some(i) = devs.iter().position(|d| d.path == default) {
        ui.device.set_selected(i as u32);
    }
    *ui.devices.borrow_mut() = devs;
}

fn selected_device(ui: &Ui) -> String {
    let i = ui.device.selected() as usize;
    ui.devices.borrow().get(i).map(|d| d.path.clone()).unwrap_or_else(|| "/dev/video0".into())
}

fn read_settings(ui: &Ui) -> ScanSettings {
    let focus_mode = dropdown_text(&ui.focus_mode);
    ScanSettings {
        device: selected_device(ui),
        focus: focus_cli(&focus_mode, ui.focus_value.value() as i64),
        exposure: ui.exposure.text().to_string(),
        method: dropdown_text(&ui.method),
        reader: dropdown_text(&ui.reader),
        set: ui.set.is_active(),
        link: ui.link.is_active(),
        price: ui.price.is_active(),
        unique: ui.unique.is_active(),
        unique_reset: false,
        max_card_count: ui.max_cards.value() as u32,
        size: ui.size.text().to_string(),
        pixel_format: dropdown_text(&ui.pixel_format),
        preview_fps: 10.0,
        preview_width: 960,
        include_price_preview: ui.include_price_preview.is_active(),
        no_save_scans: ui.no_save_scans.is_active(),
        hires_still: dropdown_text(&ui.hires),
        price_source: dropdown_text(&ui.price_source),
        flip: "auto".into(),
        votes: ui.votes.value() as u32,
        min_score: ui.min_score.value() as f32,
        timeout: ui.timeout.value(),
        once: ui.once.is_active(),
        data_dir: None,
        output: Some(PathBuf::from(ui.output.text().as_str())),
        verbose: false,
    }
}

fn start_scan(ui: &Ui) {
    if ui.session.borrow().is_some() {
        return;
    }
    let settings = read_settings(ui);
    let port = match free_local_port() {
        Ok(p) => p,
        Err(e) => {
            append_log(ui, &format!("preview port: {e}"));
            return;
        }
    };
    let addr = format!("127.0.0.1:{port}");
    match ScanSession::start(&settings, addr.clone()) {
        Ok(session) => {
            append_log(ui, &format!("Started mtgcat on {} (preview {addr})", settings.device));
            *ui.session.borrow_mut() = Some(session);
            ui.start_btn.set_sensitive(false);
            ui.stop_btn.set_sensitive(true);
            ui.preview_status.set_text("Waiting for preview…");
        }
        Err(e) => append_log(ui, &format!("start: {e:#}")),
    }
}

fn stop_scan(ui: &Ui) {
    if let Some(mut session) = ui.session.borrow_mut().take() {
        session.stop();
        append_log(ui, "Stopped scanning");
    }
    ui.start_btn.set_sensitive(true);
    ui.stop_btn.set_sensitive(false);
    ui.preview_status.set_text("Preview idle");
    let _ = save_current(ui);
}

fn pump(ui: &Ui) {
    let mut incoming = Vec::new();
    let mut logs = Vec::new();
    let mut exited = None;
    if let Some(session) = ui.session.borrow_mut().as_mut() {
        while let Ok(msg) = session.rx.try_recv() {
            match msg {
                ScanMsg::Card(c) => incoming.push(c),
                ScanMsg::Log(l) => logs.push(l),
                ScanMsg::Exit(c) => exited = Some(c),
            }
        }
        if let Some(code) = session.poll_exit() {
            exited = Some(code);
        }
        if let Ok(jpeg) = fetch_snapshot(&session.preview_addr) {
            if let Some(tex) = jpeg_texture(&jpeg) {
                ui.preview.set_paintable(Some(&tex));
                ui.preview_status.set_text("Live preview");
            }
        }
    }
    for l in logs {
        append_log(ui, &l);
    }
    if !incoming.is_empty() {
        {
            let unique = ui.unique.is_active();
            let mut rows = ui.rows.borrow_mut();
            for c in incoming {
                if unique && c.event == "card" && rows.iter().any(|r| r.name == c.name) {
                    continue;
                }
                apply_event(&mut rows, c);
            }
        }
        rebuild_list(ui);
        let _ = save_current(ui);
    }
    if let Some(code) = exited {
        ui.session.borrow_mut().take();
        ui.start_btn.set_sensitive(true);
        ui.stop_btn.set_sensitive(false);
        append_log(ui, &format!("mtgcat exited ({code})"));
        ui.preview_status.set_text("Preview idle");
    }
}

fn jpeg_texture(jpeg: &[u8]) -> Option<gdk::MemoryTexture> {
    let img = image::load_from_memory(jpeg).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let bytes = glib::Bytes::from_owned(img.into_raw());
    Some(gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, (w * 4) as usize))
}

fn rebuild_list(ui: &Ui) {
    while let Some(child) = ui.cards.first_child() {
        ui.cards.remove(&child);
    }
    for row in ui.rows.borrow().iter() {
        let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let title = gtk::Label::builder().label(&row.name).xalign(0.0).build();
        title.add_css_class("heading");
        let mut sub = row.set_label();
        if !row.price_text.is_empty() {
            if !sub.is_empty() {
                sub.push_str("  ");
            }
            sub.push_str(&row.price_text);
        }
        if row.is_ambiguous() {
            if !sub.is_empty() {
                sub.push_str("  ");
            }
            sub.push_str("ambiguous set");
        }
        let detail = gtk::Label::builder().label(&sub).xalign(0.0).build();
        detail.add_css_class("dim-label");
        line.append(&title);
        line.append(&detail);
        ui.cards.append(&line);
    }
    let total = running_total(&ui.rows.borrow());
    ui.total.set_text(&format!("Total: ${total:.2}  ({} cards)", ui.rows.borrow().len()));
}

fn fill_candidates(ui: &Ui) {
    let idx = *ui.selected.borrow();
    let rows = ui.rows.borrow();
    if let Some(row) = idx.and_then(|i| rows.get(i)) {
        if row.is_ambiguous() {
            let labels: Vec<&str> = row.set_candidates.iter().map(|s| s.as_str()).collect();
            ui.candidates.set_model(Some(&gtk::StringList::new(&labels)));
            ui.resolve_btn.set_sensitive(true);
            return;
        }
    }
    ui.candidates.set_model(Some(&gtk::StringList::new(&["(no ambiguous set)"])));
    ui.resolve_btn.set_sensitive(false);
}

fn resolve_selected(ui: &Ui) {
    let Some(idx) = *ui.selected.borrow() else { return };
    let choice = dropdown_text(&ui.candidates);
    {
        let mut rows = ui.rows.borrow_mut();
        if let Some(row) = rows.get_mut(idx) {
            if !resolve_set(row, &choice) {
                append_log(ui, "Could not parse that printing");
                return;
            }
        }
    }
    rebuild_list(ui);
    fill_candidates(ui);
    let _ = save_current(ui);
    append_log(ui, &format!("Resolved set to {choice}"));
}

fn output_path(ui: &Ui) -> PathBuf {
    PathBuf::from(ui.output.text().as_str())
}

fn save_current(ui: &Ui) -> anyhow::Result<()> {
    let path = output_path(ui);
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    save_yaml(&path, &ui.rows.borrow())?;
    Ok(())
}

fn load_into(ui: &Ui, path: &std::path::Path) {
    match load_yaml(path) {
        Ok(cards) => {
            ui.output.set_text(&path.display().to_string());
            *ui.rows.borrow_mut() = cards;
            rebuild_list(ui);
            append_log(ui, &format!("Opened {}", path.display()));
        }
        Err(e) => append_log(ui, &format!("open: {e:#}")),
    }
}

fn open_yaml(ui: &Rc<Ui>) {
    let dialog = gtk::FileDialog::new();
    dialog.set_title("Open YAML");
    let window = ui.window.clone();
    let ui = ui.clone();
    dialog.open(Some(&window), None::<&gio::Cancellable>, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                load_into(&ui, &path);
            }
        }
    });
}

fn append_log(ui: &Ui, line: &str) {
    if line.is_empty() {
        return;
    }
    let buf = ui.log.buffer();
    let mut end = buf.end_iter();
    buf.insert(&mut end, &format!("{line}\n"));
    let mark = buf.create_mark(None, &buf.end_iter(), false);
    ui.log.scroll_to_mark(&mark, 0.0, true, 0.0, 1.0);
}

fn show_about(parent: &adw::ApplicationWindow, name: &str) {
    let about = adw::AboutDialog::builder()
        .application_name(name)
        .application_icon("mtgcat")
        .developer_name("Ryan Warren")
        .version(env!("CARGO_PKG_VERSION"))
        .website("https://omdx.ca")
        .license_type(gtk::License::Agpl30)
        .comments("Desktop GUI that drives the mtgcat / mtgcatweb programs. Modified GUI front-end; recognition stays in mtgcat.")
        .build();
    about.present(Some(parent));
}
