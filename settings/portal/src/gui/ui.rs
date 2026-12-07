use gtk4::glib::MainContext;
use tokio::sync::mpsc::unbounded_channel;

pub type UiTask = Box<dyn FnOnce() + Send + 'static>;

/// A thread-safe proxy to the GTK MainContext.
///
/// Because GTK objects are `!Send`, we cannot easily share them across D-Bus task boundaries.
/// `UiProxy` can be safely cloned and moved into `zbus` request handlers, allowing those
/// background tasks to spawn work back onto the GTK main thread using `sender`
/// (which is exactly what [`run_ui_task`](crate::gui::run_ui_task) does).
///
/// # Ownership & Lifetime
///
/// This proxy holds a sender channel to the main GTK loop. It expects the receiving end
/// in the main loop to outlive any background tasks.
#[derive(Clone)]
pub struct UiProxy {
    pub context: MainContext,
    pub sender: tokio::sync::mpsc::UnboundedSender<UiTask>,
}

impl UiProxy {
    pub fn for_main_context(context: MainContext) -> Self {
        let (sender, mut receiver) = unbounded_channel::<UiTask>();
        context.spawn_local(async move {
            while let Some(task) = receiver.recv().await {
                task();
            }
        });
        Self { context, sender }
    }
}
