//! Adapt com.canonical.dbusmenu to the same GMenu presentation as GTK.
use super::*;
use crate::tray_menu::{self, Node, boolean, string};

const IFACE: &str = "com.canonical.dbusmenu";

pub(super) struct Remote {
    bus: gio::DBusConnection,
    owner: String,
    path: String,
    focus: Weak<Focus>,
    _subscription: gio::SignalSubscription,
    actions: RefCell<gio::SimpleActionGroup>,
    pending: RefCell<HashSet<i32>>,
    busy: Cell<bool>,
    dirty: Cell<bool>,
    previous: RefCell<Option<Node>>,
    menus: RefCell<HashMap<i32, gio::Menu>>,
}

pub(super) fn connect(active: &Rc<Focus>, bus: &gio::DBusConnection, owner: String, path: String) {
    let remote = Rc::new_cyclic(|weak: &Weak<Remote>| {
        let weak = weak.clone();
        let subscription = bus.subscribe_to_signal(
            Some(&owner),
            Some(IFACE),
            None,
            Some(&path),
            None,
            gio::DBusSignalFlags::NONE,
            move |s| {
                if matches!(s.signal_name, "LayoutUpdated" | "ItemsPropertiesUpdated")
                    && let Some(remote) = weak.upgrade()
                {
                    remote.reload()
                }
            },
        );
        Remote {
            bus: bus.clone(),
            owner,
            path,
            focus: Rc::downgrade(active),
            _subscription: subscription,
            actions: RefCell::default(),
            pending: RefCell::default(),
            busy: Cell::default(),
            dirty: Cell::default(),
            previous: RefCell::default(),
            menus: RefCell::default(),
        }
    });
    remote.about(0);
    active.remote.replace(Some(remote));
}

impl Remote {
    fn about(self: &Rc<Self>, id: i32) {
        if !self.pending.borrow_mut().insert(id) {
            return;
        }
        let weak = Rc::downgrade(self);
        let call = self.bus.call_future(
            Some(&self.owner),
            &self.path,
            IFACE,
            "AboutToShow",
            Some(&(id,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            800,
        );
        glib::spawn_future_local(async move {
            let reply = call.await;
            let Some(remote) = weak.upgrade() else { return };
            remote.pending.borrow_mut().remove(&id);
            if id == 0 || reply.ok().and_then(|v| v.get::<(bool,)>()) == Some((true,)) {
                remote.reload()
            }
        });
    }
    // A burst of item changes costs at most one in-flight request plus a
    // trailing refresh. Keep the same submenu models while a popup is open.
    fn reload(self: &Rc<Self>) {
        if self.busy.replace(true) {
            self.dirty.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        let (bus, owner, path) = (self.bus.clone(), self.owner.clone(), self.path.clone());
        glib::spawn_future_local(async move {
            let tree = tray_menu::layout(&bus, &owner, &path, 1024).await;
            let Some(remote) = weak.upgrade() else { return };
            remote.busy.set(false);
            if let Some(tree) = tree
                && remote.previous.borrow().as_ref() != Some(&tree)
            {
                remote.apply(&tree);
                remote.previous.replace(Some(tree));
            }
            if remote.dirty.replace(false) {
                remote.reload()
            }
        });
    }

    fn apply(self: &Rc<Self>, tree: &Node) {
        let Some(active) = self.focus.upgrade() else {
            return;
        };
        let group = gio::SimpleActionGroup::new();
        let mut menus = HashMap::new();
        let root = gio::Menu::new();
        let mut same = false;
        if let Some(previous) = self.previous.borrow().as_ref() {
            same = previous.children.len() == tree.children.len()
                && previous.children.iter().zip(&tree.children).all(|(a, b)| {
                    a.id == b.id && a.properties == b.properties && submenu(a) && submenu(b)
                });
        }
        self.fill(&root, &tree.children, &group, &mut menus);
        self.menus.replace(menus);
        active.row.insert_action_group("remote", Some(&group));
        self.actions.replace(group);
        if !same {
            active.model(root.upcast())
        }
    }

    fn fill(
        self: &Rc<Self>,
        menu: &gio::Menu,
        nodes: &[Node],
        group: &gio::SimpleActionGroup,
        menus: &mut HashMap<i32, gio::Menu>,
    ) {
        let mut section = gio::Menu::new();
        let sections = nodes.iter().any(|n| string(n, "type") == "separator");
        for node in nodes.iter().filter(|n| boolean(n, "visible", true)) {
            if string(node, "type") == "separator" {
                if section.n_items() > 0 {
                    menu.append_section(None, &section);
                    section = gio::Menu::new()
                }
                continue;
            }
            let id = node.id;
            let key = format!("item{}", id as u32);
            let name = format!("remote.{key}");
            let enabled = boolean(node, "enabled", true);
            let label = string(node, "label");
            let item = gio::MenuItem::new(Some(&label), None);
            let weak = Rc::downgrade(self);
            let action = if submenu(node) {
                let child = self.menus.borrow().get(&id).cloned().unwrap_or_default();
                if menus.contains_key(&id) {
                    continue;
                }
                menus.insert(id, child.clone());
                child.remove_all();
                self.fill(&child, &node.children, group, menus);
                item.set_submenu(Some(&child));
                item.set_attribute_value("submenu-action", Some(&name.to_variant()));
                let open = self
                    .actions
                    .borrow()
                    .action_state(&key)
                    .and_then(|v| v.get::<bool>())
                    .unwrap_or_default();
                let action = gio::SimpleAction::new_stateful(&key, None, &open.to_variant());
                action.connect_change_state(move |action, state| {
                    if let Some(state) = state
                        && action.state().as_ref() != Some(state)
                    {
                        action.set_state(state);
                        if state.get::<bool>() == Some(true)
                            && let Some(remote) = weak.upgrade()
                        {
                            remote.about(id)
                        }
                    }
                });
                action
            } else {
                let checked = node
                    .properties
                    .get("toggle-state")
                    .and_then(|v| v.get::<i32>())
                    .unwrap_or_default()
                    > 0;
                let action = match string(node, "toggle-type").as_str() {
                    "checkmark" => {
                        gio::SimpleAction::new_stateful(&key, None, &checked.to_variant())
                    }
                    "radio" => gio::SimpleAction::new_stateful(
                        &key,
                        Some(glib::VariantTy::STRING),
                        &(if checked { "on" } else { "off" }).to_variant(),
                    ),
                    _ => gio::SimpleAction::new(&key, None),
                };
                let target = action.parameter_type().map(|_| "on".to_variant());
                item.set_action_and_target_value(Some(&name), target.as_ref());
                action.connect_activate(move |_, _| {
                    if let Some(remote) = weak.upgrade() {
                        tray_menu::event(&remote.bus, &remote.owner, &remote.path, id)
                    }
                });
                if let Some(shortcut) = shortcut(node) {
                    item.set_attribute_value("accel", Some(&shortcut.to_variant()))
                }
                action
            };
            let icon = string(node, "icon-name");
            if !icon.is_empty() {
                item.set_icon(&gio::ThemedIcon::new(&icon))
            }
            action.set_enabled(enabled);
            group.add_action(&action);
            if sections {
                section.append_item(&item)
            } else {
                menu.append_item(&item)
            }
        }
        if section.n_items() > 0 {
            menu.append_section(None, &section)
        }
    }
}

fn submenu(node: &Node) -> bool {
    !node.children.is_empty() || string(node, "children-display") == "submenu"
}
fn shortcut(node: &Node) -> Option<String> {
    let keys = node.properties.get("shortcut")?.get::<Vec<Vec<String>>>()?;
    let (key, modifiers) = keys.first()?.split_last()?;
    let mut result = String::new();
    for modifier in modifiers {
        result.push_str(&format!("<{modifier}>"))
    }
    result.push_str(key);
    Some(result)
}
