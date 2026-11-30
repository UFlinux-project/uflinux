//! Where a settings row goes. The two Settings interfaces put rows in different
//! containers, so the pages take this instead of naming a widget type: a plain
//! box here, an `AdwPreferencesGroup` or `AdwExpanderRow` in the libadwaita
//! backend, which adds those impls in its own `widgets.rs`.
use gtk::prelude::*;

pub trait Append {
    fn append_row(&self, row: &impl IsA<gtk::Widget>);
}

impl Append for gtk::Box {
    fn append_row(&self, row: &impl IsA<gtk::Widget>) {
        self.append(row);
    }
}
