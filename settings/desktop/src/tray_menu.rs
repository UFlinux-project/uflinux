//! Bounded GTK representation of a com.canonical.dbusmenu layout.
use gio::prelude::*;
use glib::variant::ToVariant;
use gtk::prelude::*;
use std::collections::HashMap;

#[derive(PartialEq)]
pub(crate) struct Node {
    pub(crate) id: i32,
    pub(crate) properties: HashMap<String, glib::Variant>,
    pub(crate) children: Vec<Node>,
}
fn parse(value: &glib::Variant, depth: usize, budget: &mut usize) -> Option<Node> {
    if depth > 8 || *budget == 0 || value.type_().as_str() != "(ia{sv}av)" {
        return None;
    }
    *budget -= 1;
    let id = value.child_value(0).get::<i32>()?;
    let properties = value
        .child_value(1)
        .get::<HashMap<String, glib::Variant>>()?;
    let children = value.child_value(2);
    let mut parsed = Vec::new();
    for i in 0..children.n_children().min(*budget) {
        if *budget == 0 {
            break;
        }
        let child = children.child_value(i).as_variant()?;
        if let Some(child) = parse(&child, depth + 1, budget) {
            parsed.push(child);
        }
    }
    Some(Node {
        id,
        properties,
        children: parsed,
    })
}
pub(crate) fn string(node: &Node, name: &str) -> String {
    node.properties
        .get(name)
        .and_then(|v| v.get::<String>())
        .unwrap_or_default()
}
pub(crate) fn boolean(node: &Node, name: &str, default: bool) -> bool {
    node.properties
        .get(name)
        .and_then(|v| v.get::<bool>())
        .unwrap_or(default)
}
pub(crate) fn event(bus: &gio::DBusConnection, service: &str, path: &str, id: i32) {
    let bus = bus.clone();
    let service = service.to_string();
    let path = path.to_string();
    glib::MainContext::default().spawn_local(async move {
        let _ = bus
            .call_future(
                Some(&service),
                &path,
                "com.canonical.dbusmenu",
                "Event",
                Some(&(id, "clicked", 0i32.to_variant(), 0u32).to_variant()),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1500,
            )
            .await;
    });
}
fn fill(
    container: &gtk::Box,
    nodes: &[Node],
    bus: &gio::DBusConnection,
    item: &crate::tray::Item,
    root: &gtk::Popover,
) {
    let mut radio_group: Option<gtk::CheckButton> = None;
    for node in nodes {
        if !boolean(node, "visible", true) {
            continue;
        }
        if string(node, "type") == "separator" {
            container.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            radio_group = None;
            continue;
        }
        let label = string(node, "label");
        let enabled = boolean(node, "enabled", true);
        if !node.children.is_empty() || string(node, "children-display") == "submenu" {
            let button = gtk::MenuButton::new();
            button.set_has_frame(false);
            button.set_label(&label);
            // dbusmenu labels carry menu accelerators as "_F", so they must be read as
            // mnemonics. Without this the underscore is drawn literally.
            button.set_use_underline(true);
            button.set_sensitive(enabled);
            let popover = gtk::Popover::new();
            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            fill(&content, &node.children, bus, item, root);
            popover.set_child(Some(&content));
            button.set_popover(Some(&popover));
            container.append(&button);
            continue;
        }
        let toggle_type = string(node, "toggle-type");
        if toggle_type == "checkmark" || toggle_type == "radio" {
            let check = gtk::CheckButton::with_mnemonic(&label);
            check.set_sensitive(enabled);
            if toggle_type == "radio" {
                if let Some(group) = radio_group.as_ref() {
                    check.set_group(Some(group));
                } else {
                    radio_group = Some(check.clone());
                }
            }
            let state = node
                .properties
                .get("toggle-state")
                .and_then(|v| v.get::<i32>())
                .unwrap_or(0);
            check.set_active(state > 0);
            let bus = bus.clone();
            let item = item.clone();
            let id = node.id;
            let root = root.downgrade();
            check.connect_toggled(move |check| {
                if toggle_type == "radio" && !check.is_active() {
                    return;
                }
                event(&bus, &item.service, &item.menu, id);
                if let Some(root) = root.upgrade() {
                    root.popdown();
                }
            });
            container.append(&check);
        } else {
            let button = gtk::Button::with_mnemonic(&label);
            button.set_has_frame(false);
            button.set_sensitive(enabled);
            let icon = string(node, "icon-name");
            if !icon.is_empty() {
                // Replacing the child replaces the button's own label, so the row label has to
                // carry the mnemonic itself and point it back at the button.
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let text = gtk::Label::with_mnemonic(&label);
                text.set_mnemonic_widget(Some(&button));
                row.append(&gtk::Image::from_icon_name(&icon));
                row.append(&text);
                button.set_child(Some(&row));
            }
            let bus = bus.clone();
            let item = item.clone();
            let id = node.id;
            let root = root.downgrade();
            button.connect_clicked(move |_| {
                event(&bus, &item.service, &item.menu, id);
                if let Some(root) = root.upgrade() {
                    root.popdown();
                }
            });
            container.append(&button);
        }
    }
}
/// Refresh a menu asynchronously; callers may invoke this again on layout updates.
pub async fn load(
    bus: gio::DBusConnection,
    item: crate::tray::Item,
    popover: gtk::Popover,
    content: gtk::Box,
) {
    let _ = bus
        .call_future(
            Some(&item.service),
            &item.menu,
            "com.canonical.dbusmenu",
            "AboutToShow",
            Some(&(0i32,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1000,
        )
        .await;
    let Some(root) = layout(&bus, &item.service, &item.menu, 256).await else {
        return;
    };
    if !popover.is_visible() {
        return;
    }
    while let Some(child) = content.first_child() {
        content.remove(&child);
    }
    fill(&content, &root.children, &bus, &item, &popover);
}

pub(crate) async fn layout(
    bus: &gio::DBusConnection,
    service: &str,
    path: &str,
    mut budget: usize,
) -> Option<Node> {
    let properties = [
        "label",
        "enabled",
        "visible",
        "type",
        "children-display",
        "toggle-type",
        "toggle-state",
        "icon-name",
        "shortcut",
    ];
    let Ok(reply) = bus
        .call_future(
            Some(service),
            path,
            "com.canonical.dbusmenu",
            "GetLayout",
            Some(&(0i32, -1i32, properties.as_slice()).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            1500,
        )
        .await
    else {
        return None;
    };
    if reply.type_().as_str() != "(u(ia{sv}av))" || reply.size() > 4 * 1024 * 1024 {
        return None;
    }
    parse(&reply.child_value(1), 0, &mut budget)
}
