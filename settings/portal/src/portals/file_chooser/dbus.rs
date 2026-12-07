use crate::core::{request::run_request, response::Response, session_manager::SessionManager};
use std::collections::HashMap;
use zbus::{
    Connection, ObjectServer, Proxy, fdo, interface,
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const FILES: &str = "org.uflinux.Files";
const PATH: &str = "/org/uflinux/Files/Picker";
const INTERFACE: &str = "org.uflinux.Files.Picker1";
type Options = HashMap<String, OwnedValue>;

pub struct FileChooser {
    connection: Connection,
    sessions: SessionManager,
}

impl FileChooser {
    pub fn new(connection: Connection, sessions: SessionManager) -> Self {
        Self {
            connection,
            sessions,
        }
    }

    async fn pick(
        &self,
        server: &ObjectServer,
        header: Header<'_>,
        method: &str,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
    ) -> fdo::Result<Response<Options>> {
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::Failed("Missing sender".into()))?;
        let proxy = fdo::DBusProxy::new(&self.connection).await?;
        let portal = "org.freedesktop.portal.Desktop"
            .try_into()
            .expect("static D-Bus name");
        if proxy.get_name_owner(portal).await?.as_str() != sender.as_str() {
            return Err(fdo::Error::AccessDenied(
                "Only the portal frontend may start a picker".into(),
            ));
        }
        let picker_handle = handle.clone();
        Ok(run_request(
            server,
            self.sessions.clone(),
            &app_id,
            sender.as_str(),
            handle,
            async {
                let mut request = PickRequest {
                    handle: picker_handle,
                    connection: self.connection.clone(),
                    pending: true,
                };
                let result = async {
                    let proxy = Proxy::new(&request.connection, FILES, PATH, INTERFACE).await?;
                    proxy
                        .call::<_, _, (u32, Options)>(
                            method,
                            &(&request.handle, &app_id, parent_window, title, options),
                        )
                        .await
                }
                .await;
                if let Ok((code, values)) = result {
                    request.pending = false;
                    return match code {
                        0 => Response::success(values),
                        1 => Response::cancelled(),
                        _ => Response::other(),
                    };
                }
                if let Err(error) = result {
                    eprintln!("uflinux-desktop Files picker: {error}");
                }
                Response::other()
            },
        )
        .await)
    }
}

/// A dropped in-flight call must close its window in Files as well.
struct PickRequest {
    handle: OwnedObjectPath,
    connection: Connection,
    pending: bool,
}

impl Drop for PickRequest {
    fn drop(&mut self) {
        if self.pending {
            let connection = self.connection.clone();
            let handle = self.handle.clone();
            tokio::spawn(async move {
                let proxy = Proxy::new(&connection, FILES, PATH, INTERFACE).await?;
                proxy.call_noreply("Cancel", &(&handle,)).await
            });
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Response<Options>> {
        self.pick(
            server,
            header,
            "OpenFile",
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }

    async fn save_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Response<Options>> {
        self.pick(
            server,
            header,
            "SaveFile",
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }

    async fn save_files(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Response<Options>> {
        self.pick(
            server,
            header,
            "SaveFiles",
            handle,
            app_id,
            parent_window,
            title,
            options,
        )
        .await
    }
}
