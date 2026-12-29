use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, oneshot};
use uflinux_ai::{
    agent::{self, Session},
    history, index, local, vault,
};
use uflinux_ai_client::*;
use zbus::{Connection, fdo, message::Header};

struct Job {
    session: Session,
    cancel: oneshot::Sender<()>,
}
struct Worker {
    profile: Profile,
    engine: tokio::sync::OnceCell<index::Engine>,
    gate: Arc<Mutex<()>>,
    db: Arc<turso::Connection>,
    current: Mutex<Option<Job>>,
    refreshing: Arc<AtomicBool>,
    refresh_task: std::sync::Mutex<Option<tokio::task::AbortHandle>>,
    interactive: AtomicBool,
    stop: AtomicBool,
}
struct Flag(Arc<AtomicBool>);
impl Drop for Flag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release)
    }
}

fn allowed(p: &Profile) -> bool {
    Config::load().active() == Some(p)
        && std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|d| !std::path::PathBuf::from(d).join("uflinux-locked").exists())
}
impl Worker {
    async fn engine(&self) -> Result<index::Engine> {
        let profile = self.profile.clone();
        let engine = self
            .engine
            .get_or_try_init(|| async move {
                let p = tokio::task::spawn_blocking(move || vault::load(profile)).await??;
                Ok::<_, anyhow::Error>(Arc::new(Mutex::new(p)))
            })
            .await?;
        Ok(engine.clone())
    }
    fn refresh(&self, engine: index::Engine) -> Option<tokio::task::JoinHandle<Result<usize>>> {
        if self.refreshing.swap(true, Ordering::AcqRel) {
            return None;
        }
        let flag = Flag(self.refreshing.clone());
        let p = self.profile.clone();
        let db = self.db.clone();
        let gate = self.gate.clone();
        let task = tokio::spawn(async move {
            let _flag = flag;
            index::refresh(&db, &engine, &p, Some(&gate), |_| {}).await
        });
        self.refresh_task
            .lock()
            .unwrap()
            .replace(task.abort_handle());
        Some(task)
    }
    async fn run(&self, bus: &Connection, owner: &str, body: &str) -> Result<Value> {
        ensure!(
            body.len() < 131072 && allowed(&self.profile),
            "AI unavailable"
        );
        let v: Value = serde_json::from_str(body)?;
        let op = v["method"].as_str().unwrap_or("");
        let pid = fdo::DBusProxy::new(bus)
            .await?
            .get_connection_unix_process_id(owner.try_into()?)
            .await?;
        let exe = std::fs::read_link(format!("/proc/{pid}/exe"))?;
        ensure!(
            exe == std::path::Path::new("/usr/bin/uflinux-settings")
                || (op == "search"
                    && matches!(
                        exe.to_str(),
                        Some("/usr/bin/uflinux-files" | "/usr/bin/uflinux-desktop")
                    )),
            "Untrusted client"
        );
        if op != "refresh" {
            self.interactive.store(true, Ordering::Release);
        }
        let id = v["id"].as_str().unwrap_or("");
        match op {
            "shutdown" => {
                self.stop.store(true, Ordering::Release);
                Ok(json!(true))
            }
            "history" | "list-chats" | "get-chat" | "search-chats" | "rename-chat"
            | "delete-chat" | "clear-history" => {
                let _guard = if matches!(op, "delete-chat" | "clear-history" | "rename-chat") {
                    let guard = self.current.lock().await;
                    ensure!(guard.is_none(), "Stop the active reply first");
                    Some(guard)
                } else {
                    None
                };
                let out = history::manage(&self.db, &self.profile, op, &v).await?;
                if matches!(op, "clear-history" | "delete-chat") {
                    bus.emit_signal(
                        None::<&str>,
                        PATH,
                        BUS,
                        "HistoryChanged",
                        &(v["conversation"].as_str().unwrap_or_default(),),
                    )
                    .await?;
                }
                Ok(out)
            }
            "check-source" => {
                let s = serde_json::from_value(v["source"].clone())?;
                ensure!(
                    index::current(&s, &self.profile),
                    "File changed or access revoked"
                );
                Ok(json!(true))
            }
            "refresh" => {
                // Revoking the final permission must also purge the old index.
                if !self.profile.searchable() {
                    self.db
                        .execute_batch("DELETE FROM embeddings;DELETE FROM indexed_scope;")
                        .await?;
                    return Ok(json!(0));
                }
                let task = self
                    .refresh(self.engine().await?)
                    .context("Index already refreshing")?;
                Ok(json!(task.await??))
            }
            "search" => {
                ensure!(
                    self.profile.searchable(),
                    "Choose folders and an embedding provider first."
                );
                let engine = self.engine().await?;
                let q: index::Query = serde_json::from_value(v)?;
                let cold = index::needs_refresh(&self.db, &self.profile).await?;
                if cold {
                    if let Some(task) = self.refresh(engine.clone()) {
                        task.await??;
                    } else {
                        while self.refreshing.load(Ordering::Acquire) {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
                let _slot = self.gate.lock().await;
                let result = index::search(&self.db, &engine, &self.profile, q).await?;
                if !cold {
                    self.refresh(engine);
                }
                Ok(result)
            }
            "resolve" | "cancel" => {
                let mut current = self.current.lock().await;
                let job = current
                    .as_ref()
                    .filter(|j| j.session.owner == owner && j.session.id == id)
                    .context("No active request")?;
                if op == "cancel" {
                    let _ = current.take().unwrap().cancel.send(());
                } else {
                    let mut pending = job.session.pending.lock().await;
                    ensure!(
                        pending
                            .as_ref()
                            .is_some_and(|(seq, _)| v["sequence"] == *seq),
                        "Invalid request"
                    );
                    let _ = pending.take().unwrap().1.send(v["approved"] == true);
                }
                Ok(json!(true))
            }
            "chat" => {
                let mut q: agent::Chat = serde_json::from_value(v.clone())?;
                let structured = v.get("conversation").is_some();
                let conversation = if structured {
                    history::id(&v)?
                } else {
                    "legacy"
                };
                let forced = v["search_files"] == true;
                let visual = q.text.starts_with(visual::PREFIX);
                ensure!(
                    !forced || !visual,
                    "Visual-only messages cannot search files"
                );
                ensure!(
                    !q.text.trim().is_empty() && q.text.len() <= 8192,
                    "Message too large or empty"
                );
                ensure!(
                    !forced || self.profile.searchable(),
                    "Choose approved folders in AI Settings first."
                );
                let engine = self.engine().await?;
                let library = Arc::new(index::Library {
                    db: self.db.clone(),
                    engine: engine.clone(),
                    sources: Default::default(),
                });
                let s = Session {
                    bus: bus.clone(),
                    owner: owner.into(),
                    id: id.into(),
                    profile: self.profile.clone(),
                    question: Arc::from(q.text.as_str()),
                    library: (!visual && self.profile.searchable()).then(|| library.clone()),
                    docs_source: Default::default(),
                    pending: Default::default(),
                    serial: Default::default(),
                    budget: Arc::new(AtomicUsize::new(0)),
                };
                let (send, recv) = oneshot::channel();
                {
                    let mut current = self.current.lock().await;
                    ensure!(
                        current.is_none() && !id.is_empty(),
                        "A response is already in progress"
                    );
                    *current = Some(Job {
                        session: s.clone(),
                        cancel: send,
                    });
                }
                let response = tokio::select! {
                biased;
                _=recv=>Err(anyhow::anyhow!("Cancelled")),
                result=async{
                let _slot=self.gate.lock().await;
                if visual {q.history.clear();}
                else if structured && self.profile.history{ q.history=history::context(&self.db,conversation).await?; }
                if forced{
                   s.emit(json!({"phase":"searching"})).await?;
                   library.retrieve(&self.profile,&q.text,false).await?;
                }
                ensure!(allowed(&self.profile),"AI unavailable");
                let model=engine.lock().await.model().await?;
                agent::chat(model,s,&q).await
                }=>result,
                _=tokio::time::sleep(Duration::from_secs(590))=>Err(anyhow::anyhow!("Response timed out")),
                };
                let mut current = self.current.lock().await;
                ensure!(
                    current
                        .as_ref()
                        .is_some_and(|j| j.session.owner == owner && j.session.id == id),
                    "Cancelled"
                );
                current.take();
                let answer = response?;
                ensure!(allowed(&self.profile), "AI configuration changed");
                let sources = library.sources.get().map(Vec::as_slice).unwrap_or_default();
                let saved = if self.profile.history {
                    Some(history::save(&self.db, conversation, &q.text, &answer, sources).await?)
                } else {
                    None
                };
                drop(current);
                if library.sources.get().is_some() {
                    self.refresh(engine);
                }
                if structured {
                    Ok(json!({"answer":answer,"sources":sources,"message":saved}))
                } else {
                    Ok(json!(answer))
                }
            }
            _ => bail!("Unknown operation"),
        }
    }
}
struct Api(Arc<Worker>);
#[zbus::interface(name = "org.uflinux.AI1")]
impl Api {
    async fn request(
        &self,
        body: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &Connection,
    ) -> fdo::Result<String> {
        let owner = header
            .sender()
            .ok_or_else(|| fdo::Error::AccessDenied("No sender".into()))?;
        // Keep the worker busy through slow embedding and keyring calls.
        self.0
            .clone()
            .run(bus, owner.as_str(), body)
            .await
            .map(|v| v.to_string())
            .map_err(|e| fdo::Error::Failed(e.to_string()))
    }
    #[zbus(signal)]
    async fn history_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        conversation: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn event(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: &str,
        body: &str,
    ) -> zbus::Result<()>;
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    // SAFETY: this process owns the private database and model socket.
    unsafe {
        libc::umask(0o077);
    }
    match std::env::args().nth(1).as_deref() {
        Some(
            mode @ ("--configure" | "--seal" | "--import" | "--probe" | "--forget" | "--sign-in"),
        ) => {
            return vault::setup(mode).await;
        }
        Some(_) => bail!("Invalid operation"),
        None => {}
    }
    let Some(profile) = Config::load().active().cloned() else {
        return Ok(());
    };
    if !allowed(&profile) {
        return Ok(());
    }
    let _lock = std::fs::File::create(
        std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
            .join("uflinux-ai.lock"),
    )?;
    if _lock.try_lock().is_err() {
        return Ok(());
    }

    let db = Arc::new(index::open(&profile).await?);
    let worker = Arc::new(Worker {
        profile,
        engine: Default::default(),
        gate: Default::default(),
        db,
        current: Default::default(),
        refreshing: Default::default(),
        refresh_task: Default::default(),
        interactive: Default::default(),
        stop: Default::default(),
    });
    let bus = zbus::connection::Builder::session()?
        .name(BUS)?
        .serve_at(PATH, Api(worker.clone()))?
        .build()
        .await?;
    let dbus = fdo::DBusProxy::new(&bus).await?;
    let mut idle = Instant::now();
    while !bus.is_closed() && allowed(&worker.profile) && !worker.stop.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let owner = worker
            .current
            .lock()
            .await
            .as_ref()
            .map(|j| j.session.owner.clone());
        if let Some(name) = owner.as_ref()
            && !dbus.name_has_owner(name.as_str().try_into()?).await?
        {
            break;
        }
        if owner.is_some()
            || worker.refreshing.load(Ordering::Acquire)
            || Arc::strong_count(&worker) > 2
        {
            idle = Instant::now();
        }
        if let Some(engine) = worker.engine.get()
            && let Ok(_slot) = worker.gate.try_lock()
            && let Ok(mut p) = engine.try_lock()
            && p.runtime
                .as_ref()
                .is_some_and(|r| r.used.elapsed().as_secs() > 30 || local::pressure())
        {
            local::unload(&mut p.runtime).await;
        }
        let timeout = if worker.interactive.load(Ordering::Acquire) {
            60
        } else {
            5
        };
        if idle.elapsed().as_secs() > timeout {
            break;
        }
    }
    if let Some(task) = worker.refresh_task.lock().unwrap().take() {
        task.abort();
    }
    if let Some(job) = worker.current.lock().await.take() {
        let _ = job.cancel.send(());
    }
    if let Some(engine) = worker.engine.get()
        && let Ok(mut provider) = tokio::time::timeout(Duration::from_secs(1), engine.lock()).await
    {
        local::unload(&mut provider.runtime).await;
    }
    Ok(())
}
