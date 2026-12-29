// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Ryan Warren
// See LICENSE and NOTICE for details.

//! GTK4 / libadwaita window for the mtgcatweb phone-camera server.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib;

use crate::qr::qr_png;
use crate::webctl::{fetch_status, WebSession, WebSettings};
use crate::APP_WEB_ID;

struct Ui {
    window: adw::ApplicationWindow,
    https: gtk::Entry,
    http: gtk::Entry,
    public_url: gtk::Entry,
    device: gtk::Entry,
    size: gtk::Entry,
    fps: gtk::SpinButton,
    idle: gtk::SpinButton,
    preview: gtk::Entry,
    eager: gtk::CheckButton,
    no_device: gtk::CheckButton,
    no_http: gtk::CheckButton,
    cert: gtk::Entry,
    key: gtk::Entry,
    ca_cert: gtk::Entry,
    url_label: gtk::Label,
    ca_label: gtk::Label,
    qr: gtk::Picture,
    status: gtk::Label,
    log: gtk::TextView,
    start_btn: gtk::Button,
    stop_btn: gtk::Button,
    session: RefCell<Option<WebSession>>,
}

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_WEB_ID).build();
    app.connect_activate(build);
    app.run()
}

fn build(app: &adw::Application) {
    let defaults = WebSettings::default();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("mtgcatweb")
        .default_width(920)
        .default_height(680)
        .build();

    let header = adw::HeaderBar::new();
    let about_btn = gtk::Button::from_icon_name("help-about-symbolic");
    header.pack_end(&about_btn);

    let https = gtk::Entry::builder().text(&defaults.https).build();
    let http = gtk::Entry::builder().text(&defaults.http).build();
    let public_url = gtk::Entry::builder().placeholder_text("optional public URL").build();
    let device = gtk::Entry::builder().text(&defaults.device).build();
    let size = gtk::Entry::builder().text(&defaults.size).build();
    let fps = gtk::SpinButton::with_range(1.0, 30.0, 1.0);
    fps.set_value(defaults.out_fps);
    let idle = gtk::SpinButton::with_range(0.5, 30.0, 0.5);
    idle.set_value(defaults.idle);
    let preview = gtk::Entry::builder().text(&defaults.preview).build();
    let eager = gtk::CheckButton::with_label("Open device at startup (--eager)");
    let no_device = gtk::CheckButton::with_label("No v4l2 device (--no-device, page/TLS only)");
    let no_http = gtk::CheckButton::with_label("Do not serve the CA over HTTP");
    let cert = gtk::Entry::builder().placeholder_text("default ~/.config/mtgcatweb/server.crt").build();
    let key = gtk::Entry::builder().placeholder_text("default ~/.config/mtgcatweb/server.key").build();
    let ca_cert = gtk::Entry::builder().placeholder_text("default ~/.config/mtgcatweb/ca.crt").build();

    let start_btn = gtk::Button::with_label("Start server");
    start_btn.add_css_class("suggested-action");
    let stop_btn = gtk::Button::with_label("Stop");
    stop_btn.set_sensitive(false);

    let url_label = gtk::Label::builder().label(&defaults.camera_url()).xalign(0.0).wrap(true).selectable(true).build();
    url_label.add_css_class("title-3");
    let ca_label = gtk::Label::builder().label(&format!("CA: {}", defaults.ca_url())).xalign(0.0).wrap(true).selectable(true).build();
    let qr = gtk::Picture::new();
    qr.set_size_request(220, 220);
    qr.set_content_fit(gtk::ContentFit::Contain);
    let status = gtk::Label::builder().label("Server stopped").xalign(0.0).wrap(true).build();

    let log = gtk::TextView::new();
    log.set_editable(false);
    log.set_monospace(true);
    let log_scroll = gtk::ScrolledWindow::builder().child(&log).vexpand(true).min_content_height(140).build();

    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.set_margin_top(12);
    left.set_margin_bottom(12);
    left.set_margin_start(12);
    left.set_margin_end(8);
    left.set_width_request(340);
    left.append(&gtk::Label::builder().label("Server").xalign(0.0).css_classes(["heading"]).build());
    left.append(&field("HTTPS bind", &https));
    left.append(&field("HTTP CA bind", &http));
    left.append(&field("Public URL", &public_url));
    left.append(&field("Device", &device));
    left.append(&field("Size", &size));
    left.append(&field("Output FPS", &fps));
    left.append(&field("Idle seconds", &idle));
    left.append(&field("mtgcat preview", &preview));
    left.append(&eager);
    left.append(&no_device);
    left.append(&no_http);
    let certs = gtk::Expander::builder().label("Certificates").build();
    let cert_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    cert_box.append(&field("Certificate", &cert));
    cert_box.append(&field("Private key", &key));
    cert_box.append(&field("CA certificate", &ca_cert));
    certs.set_child(Some(&cert_box));
    left.append(&certs);
    let run = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    start_btn.set_hexpand(true);
    stop_btn.set_hexpand(true);
    run.append(&start_btn);
    run.append(&stop_btn);
    left.append(&run);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 8);
    right.set_margin_top(12);
    right.set_margin_bottom(12);
    right.set_margin_start(8);
    right.set_margin_end(12);
    right.set_hexpand(true);
    right.append(&gtk::Label::builder().label("Open on the phone").xalign(0.0).css_classes(["heading"]).build());
    right.append(&url_label);
    right.append(&ca_label);
    right.append(&qr);
    right.append(&status);
    right.append(&log_scroll);

    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&left);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&right);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&body));
    window.set_content(Some(&toolbar));

    let ui = Rc::new(Ui {
        window: window.clone(),
        https,
        http,
        public_url,
        device,
        size,
        fps,
        idle,
        preview,
        eager,
        no_device,
        no_http,
        cert,
        key,
        ca_cert,
        url_label,
        ca_label,
        qr,
        status,
        log,
        start_btn: start_btn.clone(),
        stop_btn: stop_btn.clone(),
        session: RefCell::new(None),
    });
    show_qr(&ui);

    {
        let ui = ui.clone();
        start_btn.connect_clicked(move |_| start_server(&ui));
    }
    {
        let ui = ui.clone();
        stop_btn.connect_clicked(move |_| stop_server(&ui));
    }
    {
        let ui = ui.clone();
        about_btn.connect_clicked(move |_| {
            let about = adw::AboutDialog::builder()
                .application_name("mtgcatweb")
                .application_icon("mtgcat")
                .developer_name("Ryan Warren")
                .version(env!("CARGO_PKG_VERSION"))
                .website("https://omdx.ca")
                .license_type(gtk::License::Agpl30)
                .comments("Desktop GUI that starts and watches the mtgcatweb phone-camera server.")
                .build();
            about.present(Some(&ui.window));
        });
    }
    {
        let ui = ui.clone();
        window.connect_close_request(move |_| {
            stop_server(&ui);
            glib::Propagation::Proceed
        });
    }

    let tick = ui.clone();
    glib::timeout_add_local(Duration::from_millis(500), move || {
        pump(&tick);
        glib::ControlFlow::Continue
    });

    window.present();
}

fn field(label: &str, child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let l = gtk::Label::builder().label(label).xalign(0.0).build();
    l.add_css_class("dim-label");
    b.append(&l);
    b.append(child);
    b
}

fn read_settings(ui: &Ui) -> WebSettings {
    WebSettings {
        https: ui.https.text().to_string(),
        http: ui.http.text().to_string(),
        no_http: ui.no_http.is_active(),
        public_url: ui.public_url.text().to_string(),
        device: ui.device.text().to_string(),
        size: ui.size.text().to_string(),
        out_fps: ui.fps.value(),
        idle: ui.idle.value(),
        eager: ui.eager.is_active(),
        no_device: ui.no_device.is_active(),
        preview: ui.preview.text().to_string(),
        cert: ui.cert.text().to_string(),
        key: ui.key.text().to_string(),
        ca_cert: ui.ca_cert.text().to_string(),
    }
}

fn show_qr(ui: &Ui) {
    let s = read_settings(ui);
    ui.url_label.set_text(&s.camera_url());
    ui.ca_label.set_text(&format!("Install CA first: {}", s.ca_url()));
    if let Ok(png) = qr_png(&s.camera_url(), 6) {
        if let Ok(img) = image::load_from_memory(&png) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let bytes = glib::Bytes::from_owned(rgba.into_raw());
            let tex = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, (w * 4) as usize);
            ui.qr.set_paintable(Some(&tex));
        }
    }
}

fn start_server(ui: &Ui) {
    if ui.session.borrow().is_some() {
        return;
    }
    let settings = read_settings(ui);
    show_qr(ui);
    match WebSession::start(&settings) {
        Ok(session) => {
            append_log(ui, &format!("Started mtgcatweb  {}", settings.camera_url()));
            *ui.session.borrow_mut() = Some(session);
            ui.start_btn.set_sensitive(false);
            ui.stop_btn.set_sensitive(true);
            ui.status.set_text("Starting…");
        }
        Err(e) => append_log(ui, &format!("start: {e:#}")),
    }
}

fn stop_server(ui: &Ui) {
    if let Some(mut session) = ui.session.borrow_mut().take() {
        session.stop();
        append_log(ui, "Stopped mtgcatweb");
    }
    ui.start_btn.set_sensitive(true);
    ui.stop_btn.set_sensitive(false);
    ui.status.set_text("Server stopped");
}

fn pump(ui: &Ui) {
    let mut logs = Vec::new();
    let mut exited = None;
    let status_url = read_settings(ui).status_url();
    if let Some(session) = ui.session.borrow_mut().as_mut() {
        while let Ok(line) = session.rx.try_recv() {
            logs.push(line);
        }
        if let Some(code) = session.poll_exit() {
            exited = Some(code);
        }
    }
    for l in logs {
        append_log(ui, &l);
    }
    if ui.session.borrow().is_some() {
        match fetch_status(&status_url) {
            Ok(st) => {
                let size = match (st.width, st.height) {
                    (Some(w), Some(h)) => format!("{w}x{h}"),
                    _ => "—".into(),
                };
                ui.status.set_text(&format!(
                    "Phones: {}   in {:.1} fps   {}   frames in {} / out {}   rejected {}   sink: {}   up {} s",
                    st.clients, st.fps_in, size, st.frames_in, st.frames_out, st.rejected, st.sink, st.uptime_s
                ));
            }
            Err(_) => ui.status.set_text("Waiting for /api/status…"),
        }
    }
    if let Some(code) = exited {
        ui.session.borrow_mut().take();
        ui.start_btn.set_sensitive(true);
        ui.stop_btn.set_sensitive(false);
        ui.status.set_text(&format!("mtgcatweb exited ({code})"));
        append_log(ui, &format!("mtgcatweb exited ({code})"));
    }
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
