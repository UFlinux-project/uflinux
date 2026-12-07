pub mod core;
pub mod gui;
pub mod portals;

// Allocation counting, used to validate memory-layout changes against measured
// allocation counts rather than by inspection. Test-only: the shim is never
// linked into the shipped binary or the integration-test binaries.
#[cfg(test)]
mod alloc_probe;
#[cfg(test)]
#[global_allocator]
static COUNTING_ALLOC: alloc_probe::CountingAlloc = alloc_probe::CountingAlloc;

rust_i18n::i18n!();

pub const BUS_NAME: &str = core::NAME;

/// The portal uses the desktop's GTK context for windows and one current-thread
/// D-Bus executor for its protocol handlers.
pub struct Service {
    shutdown: tokio::sync::oneshot::Sender<()>,
}

impl Service {
    pub fn is_running(&self) -> bool {
        !self.shutdown.is_closed()
    }

    pub fn start() -> std::io::Result<Self> {
        if let Ok(locale) = current_locale::current_locale() {
            if let Ok(tag) = language_tags::LanguageTag::parse(&locale) {
                rust_i18n::set_locale(tag.primary_language());
            }
        }
        let proxy = gui::UiProxy::for_main_context(gtk4::glib::MainContext::default());
        let (shutdown, shutdown_rx) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("desktop-portal".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        eprintln!("uflinux-desktop portal runtime: {error}");
                        return;
                    }
                };
                runtime.block_on(async move {
                    match core::Portal::create(&proxy).await {
                        Ok(portal) => {
                            let _ = shutdown_rx.await;
                            drop(portal);
                        }
                        Err(error) => eprintln!("uflinux-desktop portal: {error:?}"),
                    }
                });
            })?;
        Ok(Self {
            shutdown,
        })
    }
}
