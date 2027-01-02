//! Present the worker's allowlist without starting the worker or a model.
use super::mark;
use crate::widgets::tr;
use adw::prelude::*;
use settings_core::ai::tools::DOMAINS;

// xgettext cannot see literals inside glib::clone! callbacks.
const TOOLS_TITLE: &str = mark("AI tools");
const TOOLS_DESCRIPTION: &str = mark(
    "Changes need your approval. Files use shared folders only. Browser access requires a tab grant. Some tools need additional system services.",
);
const VISUAL_ANSWERS: &str = mark("Visual answers");
const VISUAL_DESCRIPTION: &str = mark("Charts and guides from this message only. No tools.");

fn example(name: &str) -> (&str, &str) {
    match name {
        "settings" => ("Settings", "Which resolutions are available on my monitor?"),
        "files" => ("Files", "Which folders have I shared with AI?"),
        "desktop" => ("Desktop", "Which applications have open windows?"),
        "diagnostics" => ("System Information", "Which graphics card do I have?"),
        "audio" => (
            "Sound",
            "Check my speaker volume and tell me if it is muted.",
        ),
        "appearance" => (
            "Appearance",
            "Which desktop layout and color scheme am I using?",
        ),
        "pointing" => (
            "Pointing Devices",
            "Is natural scrolling enabled on my touchpad?",
        ),
        "network" => ("Network and Bluetooth", "Is Bluetooth turned on?"),
        "capture" => (
            "Screen Capture",
            "What screenshot image format is configured?",
        ),
        "printing" => ("Printing", "Is the printing service running?"),
        "remote-desktop" => ("Remote Desktop", "Is Remote Desktop enabled?"),
        "software" => ("Software", "Which APK packages have updates available?"),
        "docs" => (
            "Documentation",
            "Look up desktop layouts in the UFlinux documentation.",
        ),
        "browser" => (
            "Web Browser",
            "Let me share one browser tab and summarize it.",
        ),
        _ => (name, ""),
    }
}

fn suggestion(
    dialog: &adw::Dialog,
    entry: &gtk::TextView,
    title: &str,
    prompt: &'static str,
    visual: bool,
) -> adw::ActionRow {
    let insert = adw::ActionRow::builder()
        .title(tr(title))
        .subtitle(tr(prompt))
        .use_markup(false)
        .activatable(true)
        .build();
    insert.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    insert.connect_activated(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        entry,
        move |_| {
            if !entry.is_sensitive() {
                return;
            }
            let prefix = settings_core::ai::visual::PREFIX;
            let current = super::input(&entry);
            let existing = current.strip_prefix(prefix).unwrap_or(&current);
            let mut text = if visual {
                prefix.to_owned()
            } else {
                String::new()
            };
            if !existing.is_empty() {
                text.push_str(existing);
                text.push(' ');
            }
            text.push_str(&tr(prompt));
            entry.buffer().set_text(&text);
            dialog.close();
            entry.grab_focus();
        }
    ));
    insert.set_sensitive(entry.is_sensitive());
    insert
}

pub(super) fn button(win: &adw::Window, entry: &gtk::TextView) -> gtk::Button {
    let tools = gtk::Button::with_label(&tr("Tools"));
    tools.set_tooltip_text(Some(&tr("Browse AI tools")));
    tools.connect_clicked(glib::clone!(#[weak] win, #[weak] entry, move |_| {
        let dialog=adw::Dialog::builder().title(tr(TOOLS_TITLE)).content_width(420).content_height(490).build();
        let view=adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        let group=adw::PreferencesGroup::builder()
            .description(tr(TOOLS_DESCRIPTION))
            .margin_start(16).margin_end(16).margin_bottom(18).margin_top(8).build();
        let visuals = adw::ExpanderRow::builder().title(tr(VISUAL_ANSWERS))
            .subtitle(tr(VISUAL_DESCRIPTION)).build();
        for (title,prompt) in [
            ("Bar chart", "Compare travel times in a bar chart. Walking takes 30 minutes, cycling 12 and driving 18."),
            ("Line chart", "Show a line chart of daily temperatures in °C from Monday to Friday using 12, 14, 11, 16 and 18."),
            ("Donut chart", "Show a donut chart of my sample budget. Rent is 600, food is 250 and transport is 150."),
            ("Fact sheet", "Show a fact sheet for this sample laptop with 16 GB of RAM, a 1 TB SSD and a 14-inch screen."),
            ("Step-by-step guide", "Give me an expandable step-by-step guide to taking better indoor photos."),
        ] {
            visuals.add_row(&suggestion(&dialog,&entry,title,prompt,true));
        }
        group.add(&visuals);
        for domain in DOMAINS {
            let (title,prompt)=example(domain.name);
            let row=adw::ExpanderRow::builder().title(tr(title)).build();
            for (heading,ops) in [("Information and previews",domain.reads),("Requires confirmation",domain.actions)] {
                if ops.is_empty(){continue;}
                let list=ops.iter().map(|op|op.replace('-', " ")).collect::<Vec<_>>().join(" · ");
                row.add_row(&adw::ActionRow::builder().title(tr(heading)).subtitle(list).build());
            }
            if !prompt.is_empty(){
                let insert = suggestion(&dialog, &entry, "Use example", prompt,false);
                row.add_row(&insert);
            }
            group.add(&row);
        }
        let scroll=gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&group).build();
        view.set_content(Some(&scroll));
        dialog.set_child(Some(&view));
        dialog.present(Some(&win));
    }));
    tools
}
