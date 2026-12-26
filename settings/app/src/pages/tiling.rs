//! Full Settings only. UFlinux Compositor renders the actual picker.
use super::*;
use settings_core::tiling::{Layout, MAX_LAYOUTS, Tile, UNIT};
use std::{
    cell::{Cell, RefCell},
    rc::Weak,
};

// Flags a label that reaches a helper translating it later, so the extractor
// still sees it; the helper calls `tr` when the row is built.
const fn mark(text: &str) -> &str {
    text
}

struct Page {
    app: Weak<App>,
    draft: RefCell<WindowTiling>,
    gallery: gtk::FlowBox,
    switches: [adw::SwitchRow; 4],
    sensitivity: adw::ComboRow,
    gaps: gtk::SpinButton,
    add: gtk::Button,
    syncing: Cell<bool>,
    busy: Cell<bool>,
    pending: RefCell<Option<Action>>,
}

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let options = group(parent, "Window snapping");
    options.set_description(Some(&crate::widgets::tr("Drag a window to the top center and release it over a tile. Drag to another part of the top edge to maximize.")));
    let switches = [
        mark("Tiling flyout"),
        mark("Show drag indicator"),
        mark("Placement preview"),
        mark("Enable keyboard shortcut"),
    ]
    .map(|title| {
        let switch = adw::SwitchRow::builder().title(tr(title)).build();
        options.add(&switch);
        switch
    });
    let sensitivity = combo_row(
        &options,
        "Activation sensitivity",
        &[mark("Low"), mark("Medium"), mark("High")],
        1,
    );
    let gaps = gtk::SpinButton::with_range(0., 128., 1.);
    gaps.set_numeric(true);
    let gap_row = row("Window gaps", &gaps);
    gap_row.set_property(
        "subtitle",
        crate::widgets::tr("Space around snapped windows, in logical pixels"),
    );
    options.add(&gap_row);

    let layouts = group(parent, "Layouts");
    let add = gtk::Button::with_label(&crate::widgets::tr("New Layout"));
    add.add_css_class("pill");
    layouts.set_header_suffix(Some(&add));
    let gallery = gtk::FlowBox::builder()
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(4)
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    layouts.add(&gallery);
    let reset = gtk::Button::with_label(&crate::widgets::tr("Restore Defaults"));
    reset.set_halign(gtk::Align::Center);
    parent.append(&reset);
    let page = Rc::new(Page {
        app: Rc::downgrade(app),
        draft: Default::default(),
        gallery,
        switches,
        sensitivity,
        gaps,
        add,
        syncing: Cell::new(false),
        busy: Cell::new(false),
        pending: Default::default(),
    });
    for (i, switch) in page.switches.iter().enumerate() {
        let weak = Rc::downgrade(&page);
        switch.connect_active_notify(move |s| {
            if let Some(page) = weak.upgrade() {
                page.change(|v| match i {
                    0 => v.tiling.enabled = s.is_active(),
                    1 => v.tiling.indicator = s.is_active(),
                    2 => v.tiling.preview = s.is_active(),
                    _ => v.tiling.shortcut = s.is_active(),
                });
            }
        });
    }
    let weak = Rc::downgrade(&page);
    page.sensitivity.connect_selected_notify(move |s| {
        if let Some(page) = weak.upgrade() {
            page.change(|v| v.tiling.sensitivity = s.selected() as u8);
        }
    });
    let weak = Rc::downgrade(&page);
    page.gaps.connect_value_changed(move |s| {
        if let Some(page) = weak.upgrade() {
            page.change(|v| v.gaps = s.value_as_int() as u32);
        }
    });
    let weak = Rc::downgrade(&page);
    page.add.connect_clicked(move |_| {
        if let Some(page) = weak.upgrade() {
            page.editor(None, None)
        }
    });
    let weak = Rc::downgrade(&page);
    reset.connect_clicked(move |_| {
        if let Some(page) = weak.upgrade() {
            page.confirm(
                mark("Restore default layouts and settings?"),
                mark("This will remove your custom layouts."),
                mark("Restore"),
                |p| p.submit(Action::ResetTiling {}),
            );
        }
    });
    page.sync(&app.state.borrow().window_tiling);
    app.bind_for(Surface::Full, parent, move |s| {
        if !page.busy.get() && *page.draft.borrow() != s.window_tiling {
            page.sync(&s.window_tiling)
        }
    });
}

impl Page {
    fn sync(self: &Rc<Self>, v: &WindowTiling) {
        self.syncing.set(true);
        let t = &v.tiling;
        let rebuild =
            self.gallery.first_child().is_none() || self.draft.borrow().tiling.layouts != t.layouts;
        self.draft.replace(v.clone());
        for (i, state) in [t.enabled, t.indicator, t.preview, t.shortcut]
            .into_iter()
            .enumerate()
        {
            self.switches[i].set_active(state);
            self.switches[i].set_sensitive(i == 0 || t.enabled);
        }
        self.sensitivity.set_selected(t.sensitivity.into());
        self.sensitivity.set_sensitive(t.enabled);
        self.gaps.set_value(v.gaps.into());
        if rebuild {
            self.gallery.remove_all();
            self.add.set_sensitive(t.layouts.len() < MAX_LAYOUTS);
            for (i, layout) in t.layouts.iter().enumerate() {
                self.card(layout, i, t.layouts.len());
            }
        }
        self.syncing.set(false);
    }
    fn change(self: &Rc<Self>, update: impl FnOnce(&mut WindowTiling)) {
        if self.syncing.get() {
            return;
        }
        let mut settings = self.draft.borrow().clone();
        update(&mut settings);
        if let Err(e) = settings.validate() {
            if let Some(app) = self.app.upgrade() {
                app.error(&e)
            }
            return;
        }
        self.submit(Action::SetTiling { settings });
    }
    // Serialize writes and coalesce repeated gap adjustments. Snapshot notifications
    // from unrelated pages must never replace a more recent local edit.
    fn submit(self: &Rc<Self>, action: Action) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        match &action {
            Action::SetTiling { settings } => self.sync(settings),
            _ => self.sync(&WindowTiling::default()),
        }
        self.pending.replace(Some(action));
        if self.busy.replace(true) {
            return;
        }
        let page = self.clone();
        let hold = app.application.hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            while let Some(action) = page.pending.take() {
                match bus::execute(&action).await {
                    Ok(_) => {
                        app.state.borrow_mut().window_tiling = match action {
                            Action::SetTiling { settings } => settings,
                            _ => WindowTiling::default(),
                        }
                    }
                    Err(e) => app.error(&e),
                }
            }
            page.busy.set(false);
            page.sync(&app.state.borrow().window_tiling);
        });
    }
    fn confirm(
        self: &Rc<Self>,
        title: &str,
        body: &str,
        label: &str,
        action: impl Fn(&Rc<Self>) + 'static,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let alert = adw::AlertDialog::builder()
            .heading(crate::widgets::tr(title))
            .body(crate::widgets::tr(body))
            .build();
        alert.add_response("cancel", &crate::widgets::tr("Cancel"));
        alert.add_response("confirm", &crate::widgets::tr(label));
        alert.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        alert.connect_response(Some("confirm"), move |_, _| {
            if let Some(p) = weak.upgrade() {
                action(&p)
            }
        });
        alert.present(app.parent().as_ref());
    }
    fn card(self: &Rc<Self>, layout: &Layout, i: usize, len: usize) {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
        card.add_css_class("preview");
        card.add_css_class("tiling-card");
        let preview = gtk::DrawingArea::builder()
            .content_width(112)
            .content_height(74)
            .hexpand(true)
            .build();
        let l = layout.clone();
        preview.set_draw_func(move |_, cr, w, h| draw(&l, cr, w, h, None));
        preview.set_opacity(if layout.visible { 1. } else { 0.4 });
        card.append(&preview);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let visible = gtk::CheckButton::new();
        visible.set_active(layout.visible);
        visible.set_sensitive(
            !layout.visible
                || self
                    .draft
                    .borrow()
                    .tiling
                    .layouts
                    .iter()
                    .filter(|l| l.visible)
                    .count()
                    > 1,
        );
        let show = tr("Show {layout}").replace("{layout}", &layout.name);
        visible.update_property(&[gtk::accessible::Property::Label(&show)]);
        let weak = Rc::downgrade(self);
        visible.connect_toggled(move |b| {
            if let Some(page) = weak.upgrade() {
                page.change(|v| v.tiling.layouts[i].visible = b.is_active());
            }
        });
        controls.append(&visible);
        let label = gtk::Label::builder()
            .label(&layout.name)
            .hexpand(true)
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .width_chars(5)
            .build();
        label.set_tooltip_text(Some(&layout.name));
        controls.append(&label);
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .has_frame(false)
            .tooltip_text(crate::widgets::tr("{layout} options").replace("{layout}", &layout.name))
            .build();
        let pop = gtk::Popover::new();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let can_delete = !layout.visible || visible.is_sensitive();
        for (label, enabled) in [
            ("Edit", !layout.preset),
            ("Duplicate", len < MAX_LAYOUTS),
            (mark("Move earlier"), i > 0),
            (mark("Move later"), i + 1 < len),
            ("Delete", !layout.preset && can_delete),
        ] {
            if layout.preset && matches!(label, "Edit" | "Delete") {
                continue;
            }
            let b = gtk::Button::with_label(label);
            b.add_css_class("flat");
            b.set_sensitive(enabled);
            let weak = Rc::downgrade(self);
            let popup = pop.downgrade();
            let original = layout.clone();
            b.connect_clicked(move |_| {
                if let Some(pop) = popup.upgrade() {
                    pop.popdown()
                }
                let Some(page) = weak.upgrade() else { return };
                match label {
                    "Duplicate" => page.editor(None, Some(original.clone())),
                    "Edit" => page.editor(Some(i), Some(original.clone())),
                    "Delete" => {
                        let old = original.clone();
                        page.confirm(mark("Delete layout?"), &original.name, "Delete", move |p| {
                            p.change(|v| {
                                if v.tiling.layouts.get(i) == Some(&old) {
                                    v.tiling.layouts.remove(i);
                                }
                            })
                        })
                    }
                    _ => page.change(|v| {
                        v.tiling.layouts.swap(
                            i,
                            if label == "Move earlier" {
                                i - 1
                            } else {
                                i + 1
                            },
                        )
                    }),
                }
            });
            list.append(&b);
        }
        pop.set_child(Some(&list));
        menu.set_popover(Some(&pop));
        controls.append(&menu);
        card.append(&controls);
        self.gallery.append(&card);
    }
}

fn draw(layout: &Layout, cr: &gtk::cairo::Context, w: i32, h: i32, selected: Option<usize>) {
    let style = adw::StyleManager::default();
    let accent = crate::app::accent();
    let base = if style.is_dark() { 1. } else { 0. };
    let Ok(nodes) = layout.nodes() else { return };
    for (i, node) in nodes.iter().enumerate() {
        if layout.splits[i] != 0 {
            if selected == Some(i) {
                let t = node.tile;
                let (a, _) = t.split(layout.splits[i]);
                let sx = w as f64 / UNIT as f64;
                let sy = h as f64 / UNIT as f64;
                if layout.splits[i] > 0 {
                    cr.rectangle(
                        a.right as f64 * sx - 1.5,
                        t.top as f64 * sy,
                        3.,
                        (t.bottom - t.top) as f64 * sy,
                    );
                } else {
                    cr.rectangle(
                        t.left as f64 * sx,
                        a.bottom as f64 * sy - 1.5,
                        (t.right - t.left) as f64 * sx,
                        3.,
                    );
                }
                cr.set_source_rgb(
                    accent.red().into(),
                    accent.green().into(),
                    accent.blue().into(),
                );
                let _ = cr.fill();
            }
            continue;
        }
        let tile = node.tile;
        let sx = f64::from(w) / UNIT as f64;
        let sy = f64::from(h) / UNIT as f64;
        let (x, y) = (tile.left as f64 * sx + 3., tile.top as f64 * sy + 3.);
        let width = (tile.right - tile.left) as f64 * sx - 6.;
        let height = (tile.bottom - tile.top) as f64 * sy - 6.;
        let radius = 5_f64.min(width / 2.).min(height / 2.).max(0.);
        cr.new_sub_path();
        let quarter = std::f64::consts::FRAC_PI_2;
        for (a, b, angle) in [
            (x + width - radius, y + radius, -1.),
            (x + width - radius, y + height - radius, 0.),
            (x + radius, y + height - radius, 1.),
            (x + radius, y + radius, 2.),
        ] {
            cr.arc(a, b, radius, angle * quarter, (angle + 1.) * quarter);
        }
        cr.close_path();
        if selected == Some(i) || (selected.is_none() && layout.visible) {
            cr.set_source_rgba(
                accent.red().into(),
                accent.green().into(),
                accent.blue().into(),
                if selected.is_some() { 0.9 } else { 0.66 },
            );
        } else {
            cr.set_source_rgba(base, base, base, 0.18)
        }
        let _ = cr.fill();
    }
}

// A divider edit is a single undo step regardless of the number of pointer events.
struct Editor {
    layout: RefCell<Layout>,
    selected: Cell<usize>,
    history: RefCell<Vec<(Vec<i32>, usize)>>,
    canvas: gtk::DrawingArea,
    message: gtk::Label,
    ratio: gtk::SpinButton,
    syncing: Cell<bool>,
    undo: gtk::Button,
    merge: gtk::Button,
    split_buttons: [gtk::Button; 2],
    pick: gtk::DropDown,
}

impl Editor {
    fn refresh(&self) {
        self.syncing.set(true);
        let layout = self.layout.borrow();
        let nodes = layout.nodes().expect("only valid edits enter the canvas");
        let i = self.selected.get();
        let leaf = layout.splits[i] == 0;
        // List dividers too. A divider with two subtrees has no leaf directly
        // beside it, but still needs to be adjustable from the keyboard.
        if self
            .pick
            .model()
            .is_none_or(|m| m.n_items() != nodes.len() as u32)
        {
            let model = gtk::StringList::new(&[]);
            for n in 1..=nodes.len().div_ceil(2) {
                model.append(&tr("Tile {number}").replace("{number}", &n.to_string()));
            }
            for n in 1..=nodes.len() / 2 {
                model.append(&tr("Divider {number}").replace("{number}", &n.to_string()));
            }
            self.pick.set_model(Some(&model));
        }
        let offset = if leaf { 0 } else { nodes.len().div_ceil(2) };
        let current = offset
            + layout.splits[..i]
                .iter()
                .filter(|&&r| (r == 0) == leaf)
                .count();
        self.pick.set_selected(current as u32);
        for button in &self.split_buttons {
            button.set_sensitive(leaf && nodes.len() < 2 * settings_core::tiling::MAX_TILES - 1);
        }
        let divider = if leaf { nodes[i].parent } else { Some(i) };
        self.merge
            .set_sensitive(divider.is_some_and(|p| nodes[p].end == p + 3));
        self.undo.set_sensitive(!self.history.borrow().is_empty());
        self.ratio.set_sensitive(divider.is_some());
        self.ratio
            .set_value(divider.map_or(50., |p| layout.splits[p].abs() as f64 / 120.));
        self.canvas.queue_draw();
        self.syncing.set(false);
    }
    fn checkpoint(&self) {
        let mut history = self.history.borrow_mut();
        if history.len() == 64 {
            history.remove(0);
        }
        history.push((self.layout.borrow().splits.clone(), self.selected.get()));
    }
    fn edit(&self, splits: Vec<i32>, selected: usize, save: bool) {
        let mut candidate = self.layout.borrow().clone();
        candidate.splits = splits;
        if let Err(e) = candidate.nodes() {
            self.message.set_text(&e);
            self.refresh();
            return;
        }
        self.message.set_text("");
        if save && candidate.splits != self.layout.borrow().splits {
            self.checkpoint()
        }
        self.layout.replace(candidate);
        self.selected.set(selected);
        self.refresh();
    }
    fn split(&self, ratio: i32) {
        let i = self.selected.get();
        let mut s = self.layout.borrow().splits.clone();
        s.splice(i..=i, [ratio, 0, 0]);
        self.edit(s, i + 1, true);
    }
    fn merge(&self) {
        let i = self.selected.get();
        let mut s = self.layout.borrow().splits.clone();
        let Ok(nodes) = self.layout.borrow().nodes() else {
            return;
        };
        let divider = if s[i] == 0 { nodes[i].parent } else { Some(i) };
        if let Some(p) = divider.filter(|&p| nodes[p].end == p + 3) {
            s.splice(p..p + 3, [0]);
            self.edit(s, p, true);
        }
    }
    fn coordinate(&self, x: f64, y: f64) -> (i32, i32) {
        let unit = |v: f64, extent: i32| (v * UNIT as f64 / extent.max(1) as f64).round() as i32;
        (unit(x, self.canvas.width()), unit(y, self.canvas.height()))
    }
    fn divider(&self, x: f64, y: f64) -> Option<(usize, Tile)> {
        let (x, y) = self.coordinate(x, y);
        let layout = self.layout.borrow();
        let nodes = layout.nodes().ok()?;
        nodes.iter().enumerate().find_map(|(i, n)| {
            let r = layout.splits[i];
            let t = n.tile;
            if r == 0 || x < t.left || x > t.right || y < t.top || y > t.bottom {
                return None;
            }
            let (a, _) = t.split(r);
            let d = if r > 0 {
                (x - a.right).abs() * self.canvas.width()
            } else {
                (y - a.bottom).abs() * self.canvas.height()
            };
            (d <= 6 * UNIT).then_some((i, t))
        })
    }
    fn gestures(self: &Rc<Self>) {
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(ed) = weak.upgrade() {
                let cursor = match ed.divider(x, y) {
                    Some((i, _)) if ed.layout.borrow().splits[i] > 0 => "col-resize",
                    Some(_) => "row-resize",
                    None => "pointer",
                };
                ed.canvas.set_cursor_from_name(Some(cursor));
            }
        });
        self.canvas.add_controller(motion);
        let drag = gtk::GestureDrag::new();
        let active = Rc::new(Cell::new(None));
        let divider = active.clone();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, x, y| {
            if let Some(ed) = weak.upgrade() {
                divider.set(ed.divider(x, y));
                if let Some((index, _)) = divider.get() {
                    ed.checkpoint();
                    ed.selected.set(index);
                    ed.refresh();
                    return;
                }
                let (x, y) = ed.coordinate(x, y);
                let layout = ed.layout.borrow();
                if let Ok(nodes) = layout.nodes() {
                    for (i, n) in nodes.into_iter().enumerate() {
                        let t = n.tile;
                        if layout.splits[i] == 0
                            && x >= t.left
                            && x < t.right
                            && y >= t.top
                            && y < t.bottom
                        {
                            ed.selected.set(i);
                            ed.refresh();
                            break;
                        }
                    }
                }
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, dx, dy| {
            let (Some(ed), Some((i, t)), Some((x, y))) =
                (weak.upgrade(), active.get(), gesture.start_point())
            else {
                return;
            };
            let (x, y) = ed.coordinate(x + dx, y + dy);
            let mut s = ed.layout.borrow().splits.clone();
            if !s.get(i).is_some_and(|&r| r != 0) {
                return;
            }
            let (pos, span) = if s[i] > 0 {
                (x - t.left, t.right - t.left)
            } else {
                (y - t.top, t.bottom - t.top)
            };
            let mut ratio = pos.clamp(1, span - 1) * UNIT / span;
            for snap in [UNIT / 4, UNIT / 3, UNIT / 2, 2 * UNIT / 3, 3 * UNIT / 4] {
                if (ratio - snap).abs() < UNIT / 60 {
                    ratio = snap;
                }
            }
            s[i] = s[i].signum() * ratio;
            ed.edit(s, ed.selected.get(), false);
        });
        self.canvas.add_controller(drag);
    }
}
impl Page {
    fn editor(self: &Rc<Self>, index: Option<usize>, source: Option<Layout>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (sheet, content) = dialog(
            &app,
            if index.is_some() {
                mark("Edit Layout")
            } else {
                mark("New Layout")
            },
        );
        sheet.set_height(544);
        let mut layout = source.clone().unwrap_or(Layout {
            name: String::new(),
            visible: true,
            preset: false,
            splits: vec![0],
        });
        if index.is_none() {
            layout.name = if layout.name.is_empty() {
                mark("Custom layout").into()
            } else {
                format!("{} copy", layout.name.chars().take(40).collect::<String>())
            };
            let stem = layout.name.clone();
            let mut n = 2;
            while self
                .draft
                .borrow()
                .tiling
                .layouts
                .iter()
                .any(|l| l.name.eq_ignore_ascii_case(&layout.name))
            {
                layout.name = format!("{stem} {n}");
                n += 1;
            }
            layout.visible = true;
            layout.preset = false;
        }
        let original = layout.splits.clone();
        let name = gtk::Entry::builder()
            .text(&layout.name)
            .max_length(48)
            .placeholder_text(crate::widgets::tr("Layout name"))
            .build();
        name.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
            "Layout name",
        ))]);
        content.append(&name);
        let instructions = gtk::Label::builder()
            .label(crate::widgets::tr(
                "Select a tile to split it. Drag a divider or adjust its position below.",
            ))
            .wrap(true)
            .xalign(0.)
            .build();
        instructions.add_css_class("dim-label");
        content.append(&instructions);
        let canvas = gtk::DrawingArea::builder()
            .content_height(230)
            .hexpand(true)
            .build();
        let preview = gtk::Box::new(gtk::Orientation::Vertical, 0);
        preview.add_css_class("preview");
        preview.append(&canvas);
        content.append(&preview);
        let pick = gtk::DropDown::from_strings(&[]);
        pick.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
            "Tile or divider",
        ))]);
        let ratio = gtk::SpinButton::with_range(10., 90., 1.);
        ratio.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
            "Divider position in percent",
        ))]);
        let undo = gtk::Button::with_label(&crate::widgets::tr("Undo"));
        let merge = gtk::Button::with_label(&crate::widgets::tr("Merge"));
        let message = gtk::Label::new(None);
        message.set_wrap(true);
        message.add_css_class("error");
        let ed = Rc::new(Editor {
            layout: RefCell::new(layout),
            selected: Cell::new(original.iter().position(|&s| s == 0).unwrap_or(0)),
            history: Default::default(),
            canvas,
            message,
            ratio,
            syncing: Cell::new(false),
            undo,
            merge,
            split_buttons: [mark("Split vertically"), mark("Split horizontally")]
                .map(|s| gtk::Button::with_label(s)),
            pick,
        });
        let weak = Rc::downgrade(&ed);
        ed.canvas.set_draw_func(move |_, cr, w, h| {
            if let Some(ed) = weak.upgrade() {
                draw(&ed.layout.borrow(), cr, w, h, Some(ed.selected.get()))
            }
        });
        let tools = adw::WrapBox::builder()
            .child_spacing(6)
            .line_spacing(6)
            .build();
        tools.set_halign(gtk::Align::Center);
        tools.append(&ed.pick);
        tools.append(&gtk::Label::new(Some(&crate::widgets::tr("Position (%)"))));
        tools.append(&ed.ratio);
        content.append(&tools);
        let weak = Rc::downgrade(&ed);
        ed.pick.connect_selected_notify(move |s| {
            if let Some(ed) = weak.upgrade().filter(|e| !e.syncing.get()) {
                let i = {
                    let l = ed.layout.borrow();
                    let indices = |leaf| {
                        l.splits
                            .iter()
                            .enumerate()
                            .filter(move |(_, r)| (**r == 0) == leaf)
                    };
                    indices(true)
                        .chain(indices(false))
                        .nth(s.selected() as usize)
                        .map(|(i, _)| i)
                };
                if let Some(i) = i {
                    ed.selected.set(i);
                    ed.refresh()
                }
            }
        });
        let weak = Rc::downgrade(&ed);
        ed.ratio.connect_value_changed(move |spin| {
            if let Some(ed) = weak.upgrade().filter(|e| !e.syncing.get()) {
                let mut s = ed.layout.borrow().splits.clone();
                let i = ed.selected.get();
                let nodes = ed.layout.borrow().nodes().unwrap();
                if let Some(p) = if s[i] == 0 { nodes[i].parent } else { Some(i) } {
                    s[p] = s[p].signum() * spin.value_as_int() * 120;
                    ed.edit(s, i, true);
                }
            }
        });
        let actions = adw::WrapBox::builder()
            .child_spacing(6)
            .line_spacing(6)
            .justify(adw::JustifyMode::Spread)
            .build();
        for (button, ratio) in ed.split_buttons.iter().zip([UNIT / 2, -UNIT / 2]) {
            let weak = Rc::downgrade(&ed);
            button.connect_clicked(move |_| {
                if let Some(ed) = weak.upgrade() {
                    ed.split(ratio)
                }
            });
            actions.append(button);
        }
        let weak = Rc::downgrade(&ed);
        ed.merge.connect_clicked(move |_| {
            if let Some(ed) = weak.upgrade() {
                ed.merge()
            }
        });
        actions.append(&ed.merge);
        let weak = Rc::downgrade(&ed);
        ed.undo.connect_clicked(move |_| {
            if let Some(ed) = weak.upgrade() {
                let prev = ed.history.borrow_mut().pop();
                if let Some((s, i)) = prev {
                    ed.edit(s, i, false)
                }
            }
        });
        actions.append(&ed.undo);
        let reset = gtk::Button::with_label(&crate::widgets::tr("Reset"));
        let weak = Rc::downgrade(&ed);
        reset.connect_clicked(move |_| {
            if let Some(ed) = weak.upgrade() {
                ed.edit(
                    original.clone(),
                    original.iter().position(|&v| v == 0).unwrap_or(0),
                    true,
                )
            }
        });
        reset.set_halign(gtk::Align::Start);
        reset.set_hexpand(true);
        content.append(&actions);
        content.append(&ed.message);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        buttons.append(&reset);
        let cancel = gtk::Button::with_label(&crate::widgets::tr("Cancel"));
        let dialog = sheet.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = dialog.upgrade() {
                d.close()
            }
        });
        buttons.append(&cancel);
        let save = gtk::Button::with_label(&crate::widgets::tr("Save"));
        primary(&save);
        let weak = Rc::downgrade(self);
        let dialog = sheet.downgrade();
        ed.refresh();
        ed.gestures();
        save.connect_clicked(move |_| {
            let Some(page) = weak.upgrade() else { return };
            let mut settings = page.draft.borrow().clone();
            let mut candidate = ed.layout.borrow().clone();
            candidate.name = name.text().trim().to_owned();
            let layouts = &mut settings.tiling.layouts;
            if let Some(i) = index {
                if layouts.get(i) != source.as_ref() {
                    ed.message
                        .set_text(&crate::widgets::tr("Layouts changed. Reopen this editor."));
                    return;
                }
                layouts[i] = candidate;
            } else {
                layouts.push(candidate)
            }
            match settings.validate() {
                Err(e) => ed.message.set_text(&e),
                Ok(()) => {
                    page.submit(Action::SetTiling { settings });
                    if let Some(d) = dialog.upgrade() {
                        d.close()
                    }
                }
            }
        });
        buttons.append(&save);
        content.append(&buttons);
        sheet.present();
    }
}
