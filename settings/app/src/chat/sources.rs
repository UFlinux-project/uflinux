use super::*;
use chats::Source;

pub(super) fn finish(turn: &gtk::Box, answer: &str, sources: Vec<Source>) {
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let copy = icon("edit-copy-symbolic", "Copy reply");
    let text = answer.to_owned();
    copy.connect_clicked(move |b| b.clipboard().set_text(&text));
    actions.append(&copy);
    if !sources.is_empty() {
        let files = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        let show = gtk::ToggleButton::builder()
            .label(format!("{} · {}", tr("Sources"), sources.len()))
            .css_classes(["flat"])
            .build();
        show.bind_property("active", &files, "visible")
            .sync_create()
            .build();
        actions.append(&show);
        turn.append(&actions);
        turn.append(&files);
        for source in sources {
            let path = std::path::Path::new(&source.path);
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(name.as_ref())
                .subtitle(&source.path)
                .title_lines(1)
                .subtitle_lines(1)
                .build();
            let thumb = gtk::Image::from_icon_name(if source.image {
                "image-x-generic-symbolic"
            } else {
                "text-x-generic-symbolic"
            });
            row.add_prefix(&thumb);
            if source.image {
                let file = gio::File::for_path(path);
                show.connect_toggled(glib::clone!(
                    #[weak]
                    thumb,
                    move |b| {
                        if !b.is_active() {
                            return;
                        }
                        file.query_info_async(
                            "thumbnail::path",
                            gio::FileQueryInfoFlags::NONE,
                            glib::Priority::LOW,
                            gio::Cancellable::NONE,
                            glib::clone!(
                                #[weak]
                                thumb,
                                move |r| {
                                    if let Ok(info) = r
                                        && let Some(p) =
                                            info.attribute_byte_string("thumbnail::path")
                                    {
                                        thumb.set_from_file(Some(p.as_str()));
                                        thumb.set_pixel_size(36);
                                    }
                                }
                            ),
                        );
                    }
                ));
            }
            for parent in [false, true] {
                let b = if parent {
                    icon("folder-open-symbolic", "Show in Files")
                } else {
                    icon("document-open-symbolic", "Open file")
                };
                b.set_valign(gtk::Align::Center);
                b.connect_clicked(glib::clone!(
                    #[strong]
                    source,
                    move |b| {
                        let win = b.root().and_downcast::<gtk::Window>();
                        glib::spawn_future_local(glib::clone!(
                            #[weak]
                            b,
                            #[strong]
                            source,
                            async move {
                                let res = async {
                                    assistant::call(
                                        json!({"method":"check-source","source":source}),
                                    )
                                    .await?;
                                    let launch = gtk::FileLauncher::new(Some(
                                        &gio::File::for_path(&source.path),
                                    ));
                                    if parent {
                                        launch.open_containing_folder_future(win.as_ref()).await
                                    } else {
                                        launch.launch_future(win.as_ref()).await
                                    }
                                    .map_err(|e| e.to_string())
                                }
                                .await;
                                if let Err(e) = res {
                                    b.set_tooltip_text(Some(&e));
                                    b.set_icon_name("dialog-warning-symbolic");
                                }
                            }
                        ));
                    }
                ));
                row.add_suffix(&b);
            }
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build();
            list.append(&row);
            files.append(&list);
            if !source.excerpt.is_empty() {
                files.append(
                    &gtk::Label::builder()
                        .wrap(true)
                        .lines(4)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .label(&source.excerpt)
                        .selectable(true)
                        .xalign(0.)
                        .css_classes(["caption"])
                        .build(),
                );
            }
        }
    } else {
        turn.append(&actions)
    }
}
