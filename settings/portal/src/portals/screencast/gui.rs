use super::{Source, mutter::Target, tr};
use crate::gui::{
    PortalDispatcher, UiError, UiProxy, dialog::CustomDialog, run_ui_task,
    windowing::external_window::setup_window,
};
use gtk4::{gio, glib, prelude::*};
use std::{cell::Cell, rc::Rc};

pub(super) async fn choose(
    proxy: &UiProxy,
    app_id: String,
    parent: String,
    activation_token: Option<String>,
    targets: Vec<Target>,
    multiple: bool,
    can_remember: bool,
) -> Result<(Vec<Source>, bool), UiError> {
    run_ui_task(
        proxy,
        move |send, context, closed| {
            let dialog = CustomDialog::new(&tr("Share Your Screen"), true);
            let app_name = if app_id.is_empty() {
                tr("An application")
            } else {
                let desktop_id = format!("{app_id}.desktop");
                gio::AppInfo::all()
                    .into_iter()
                    .find(|app| app.id().as_deref() == Some(desktop_id.as_str()))
                    .map_or(app_id, |app| app.name().to_string())
            };
            let intro = gtk4::Label::new(None);
            intro.set_text(&format!("{app_name}\n{}", tr("Choose what to share.")));
            intro.set_wrap(true);
            intro.set_xalign(0.);
            dialog.content_area.append(&intro);

            let list = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
            let scroll = gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .min_content_height(120)
                .vexpand(true)
                .child(&list)
                .build();
            dialog.content_area.append(&scroll);
            let remember = gtk4::ToggleButton::with_label(&tr("Remember this selection"));
            remember.set_halign(gtk4::Align::Start);
            if can_remember {
                dialog.content_area.append(&remember);
            }
            let cancel = gtk4::Button::with_label(&tr("Cancel"));
            let share = gtk4::Button::with_label(&tr("Share"));
            share.add_css_class("suggested-action");
            share.set_sensitive(false);
            dialog.action_area.append(&cancel);
            dialog.action_area.append(&share);

            let mut rows = Vec::<(gtk4::ToggleButton, Source)>::new();
            let selected = Rc::new(Cell::new(0usize));
            for target in targets {
                let button = gtk4::ToggleButton::with_label(&target.label);
                if let Some(label) = button.child().and_downcast::<gtk4::Label>() {
                    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    label.set_xalign(0.);
                }
                if !multiple && let Some((first, _)) = rows.first() {
                    button.set_group(Some(first));
                }
                button.connect_toggled(glib::clone!(
                    #[weak]
                    share,
                    #[strong]
                    selected,
                    move |button| {
                        let count = if button.is_active() {
                            selected.get() + 1
                        } else {
                            selected.get().saturating_sub(1)
                        };
                        selected.set(count);
                        share.set_sensitive(count != 0);
                    }
                ));
                list.append(&button);
                rows.push((button, target.source));
            }
            cancel.connect_clicked(glib::clone!(
                #[weak(rename_to = window)]
                dialog.window,
                move |_| window.close()
            ));
            let accept = send.clone();
            share.connect_clicked(move |_| {
                let sources = rows
                    .iter()
                    .filter(|(button, _)| button.is_active())
                    .map(|(_, source)| source.clone())
                    .collect::<Vec<_>>();
                if !sources.is_empty() {
                    let _ = accept.dispatch(Ok((sources, can_remember && remember.is_active())));
                }
            });
            let reject = send.clone();
            dialog.window.connect_close_request(move |_| {
                let _ = reject.dispatch(Err(UiError::Rejected));
                glib::Propagation::Proceed
            });
            let keys = gtk4::EventControllerKey::new();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    let _ = send.dispatch(Err(UiError::Rejected));
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            dialog.window.add_controller(keys);
            setup_window(&dialog.window, &parent, activation_token.as_deref());
            dialog.window.present();
            context.spawn_local(async move {
                let _ = closed.await;
                dialog.window.destroy();
            });
        },
        || UiError::Closed,
    )
    .await
}
