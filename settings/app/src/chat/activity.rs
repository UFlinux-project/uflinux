//! Compact, per-message activity. Only show operations and outcomes reported
//! by the worker, never model-generated progress text or raw tool results.
use crate::widgets::tr;
use adw::prelude::*;
use serde_json::Value;
use std::cell::{OnceCell, RefCell};

pub(super) struct Activity {
    container: gtk::Box,
    summary: gtk::Label,
    details: OnceCell<gtk::Label>,
    rows: RefCell<Vec<String>>,
    running: RefCell<Option<String>>,
}

impl Activity {
    pub fn new(thread: &gtk::Box) -> Self {
        let summary = gtk::Label::builder()
            .xalign(0.)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build();
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.append(&summary);
        container.set_visible(false);
        thread.append(&container);
        Self {
            container,
            summary,
            details: Default::default(),
            rows: Default::default(),
            running: Default::default(),
        }
    }

    fn details(&self) -> &gtk::Label {
        self.details.get_or_init(|| {
            let details = gtk::Label::builder()
                .xalign(0.)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .css_classes(["caption"])
                .margin_top(5)
                .margin_start(20)
                .selectable(true)
                .build();
            self.container.remove(&self.summary);
            let expander = gtk::Expander::builder()
                .label_widget(&self.summary)
                .child(&details)
                .build();
            self.container.append(&expander);
            details
        })
    }

    pub fn step(&self, event: &Value, detail: &Value, status: &str) {
        let mut rows = self.rows.borrow_mut();
        let step = event["step"].as_u64().unwrap_or(1) as usize;
        if step == 0 || step > rows.len() + 1 {
            return;
        }
        let description = format!(
            "{} · {}",
            detail["tool"].as_str().unwrap_or("").replace('-', " "),
            detail["operation"].as_str().unwrap_or("").replace('-', " ")
        );
        self.running
            .replace(event.get("outcome").is_none().then(|| description.clone()));
        if step > rows.len() {
            rows.push(String::new());
        }
        rows[step - 1] = format!("{step}. {description} · {status}");
        if rows.len() > 1 {
            self.details().set_text(&rows.join("\n"));
        }
        self.summary
            .set_text(&format!("{} {step} · {description} · {status}", tr("Step")));
        self.container.set_visible(true);
    }

    pub fn finish(&self, searched: bool) {
        let mut rows = self.rows.borrow_mut();
        if let Some(operation) = self.running.take() {
            let step = rows.len();
            rows[step - 1] = format!("{step}. {operation} · {}", tr("Interrupted"));
            if let Some(details) = self.details.get() {
                details.set_text(&rows.join("\n"));
            }
        }
        match rows.len() {
            0 if searched => self.summary.set_text(&tr("File search")),
            0 => self.summary.set_text(&tr("No tools used")),
            1 => self.summary.set_text(&rows[0]),
            count => self
                .summary
                .set_text(&format!("{} · {count}", tr("Tool activity"))),
        }
        self.container.set_visible(true);
    }
}
