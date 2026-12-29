//! Session-bus client for the file manager's search index.
use futures_util::future::{Either, select};
use gio::prelude::*;
use glib::variant::ToVariant;
use serde::Deserialize;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const NAME: &str = "org.uflinux.Search1";
const PATH: &str = "/org/uflinux/Search";
const PAGE_SIZE: usize = 20;

/// Advisory only. A missing or unresponsive daemon must never block updates.
pub async fn indexing() -> bool {
    let check = async {
        let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
        let reply = bus
            .call_future(
                Some(NAME),
                PATH,
                NAME,
                "Indexing",
                Some(&("{}",).to_variant()),
                Some(glib::VariantTy::new("(s)").ok()?),
                gio::DBusCallFlags::NO_AUTO_START,
                250,
            )
            .await
            .ok()?;
        let (body,) = reply.get::<(String,)>()?;
        Some(body == "true")
    };
    matches!(
        glib::future_with_timeout(Duration::from_millis(250), check).await,
        Ok(Some(true))
    )
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub mime: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "reply")]
enum Reply {
    #[serde(rename = "search")]
    Search { hits: Vec<Hit> },
}

#[derive(Clone, Copy)]
enum Index {
    Apps,
    Files,
}

impl Index {
    const ALL: [Self; 2] = [Self::Apps, Self::Files];

    fn method(self) -> (&'static str, &'static str) {
        match self {
            Self::Apps => ("SearchApps", "search-apps"),
            Self::Files => ("SearchFiles", "search-files"),
        }
    }
}

#[derive(Deserialize)]
struct Ready {
    apps: bool,
    files: bool,
}

#[derive(Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub pending: bool,
    pub unavailable: bool,
    call: Option<gio::Cancellable>,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub struct Options {
    pub semantic: bool,
    pub apps: bool,
    pub files: bool,
    pub hidden: bool,
    pub content: bool,
}

#[derive(Default)]
struct Query {
    text: String,
    options: Options,
    timer: Option<glib::SourceId>,
    apps: Results,
    files: Results,
}

impl Query {
    fn results(&mut self, index: Index) -> &mut Results {
        match index {
            Index::Apps => &mut self.apps,
            Index::Files => &mut self.files,
        }
    }
}

type Changed = Box<dyn Fn()>;

#[derive(Default)]
pub struct Search {
    stopped: Cell<bool>,
    query: RefCell<Query>,
    bus: RefCell<Option<gio::DBusConnection>>,
    changed: RefCell<Option<Changed>>,
    signals: RefCell<Option<gio::SignalSubscription>>,
}

impl Search {
    pub fn on_changed(&self, callback: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(callback)));
    }

    pub fn stop(self: &Rc<Self>) {
        self.stopped.set(true);
        self.set_text("", Options::default());
        self.signals.take();
        self.bus.take();
    }

    /// Validate the provider before enabling search. No file crawl until
    /// the first query. Opening Search can warm the small app index.
    pub async fn available(self: &Rc<Self>, warm: bool) -> bool {
        let Ok(bus) = self.connection().await else {
            return false;
        };
        Self::prepare(&bus, warm, false).await.is_some()
    }

    async fn prepare(bus: &gio::DBusConnection, apps: bool, files: bool) -> Option<Ready> {
        let body = serde_json::json!({"apps":apps,"files":files}).to_string();
        bus.call_future(
            Some(NAME),
            PATH,
            NAME,
            "PrepareSearch",
            Some(&(body,).to_variant()),
            Some(glib::VariantTy::new("(s)").unwrap()),
            gio::DBusCallFlags::NONE,
            3000,
        )
        .await
        .ok()
        .and_then(|v| v.get::<(String,)>())
        .and_then(|(body,)| serde_json::from_str(&body).ok())
    }

    fn notify(&self) {
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed();
        }
    }

    pub fn results(&self, read: impl FnOnce(&Results, &Results)) {
        let query = self.query.borrow();
        read(&query.apps, &query.files);
    }

    pub fn set_text(self: &Rc<Self>, text: &str, options: Options) {
        let text = text.trim();
        let previous = {
            let mut state = self.query.borrow_mut();
            if state.text == text && state.options == options {
                return;
            }
            std::mem::replace(
                &mut *state,
                Query {
                    text: text.to_owned(),
                    options,
                    ..Query::default()
                },
            )
        };
        if let Some(timer) = previous.timer {
            timer.remove();
        }
        for call in [previous.apps.call, previous.files.call]
            .into_iter()
            .flatten()
        {
            call.cancel();
        }
        if text.is_empty() {
            return;
        }
        let mut state = self.query.borrow_mut();
        state.apps.pending = options.apps;
        state.files.pending = options.files;
        let weak = Rc::downgrade(self);
        state.timer = Some(glib::timeout_add_local_once(
            Duration::from_millis(if options.semantic { 550 } else { 120 }),
            move || {
                if let Some(search) = weak.upgrade() {
                    search.query.borrow_mut().timer.take();
                    for index in Index::ALL {
                        search.request(index);
                    }
                }
            },
        ));
    }

    /// File results are optional alongside apps. In Files-only mode they
    /// are the sole indication that the provider is working.
    pub fn failed(&self) -> bool {
        let q = self.query.borrow();
        q.apps.unavailable || (!q.options.apps && q.files.unavailable)
    }

    pub fn apps_pending(&self) -> bool {
        self.query.borrow().apps.pending
    }
    fn request(self: &Rc<Self>, index: Index) {
        let call = gio::Cancellable::new();
        let text = {
            let mut query = self.query.borrow_mut();
            if query.text.is_empty() || query.timer.is_some() {
                return;
            }
            if !match index {
                Index::Apps => query.options.apps,
                Index::Files => query.options.files,
            } {
                return;
            }
            let results = query.results(index);
            results.pending = true;
            if let Some(previous) = results.call.replace(call.clone()) {
                previous.cancel();
            }
            query.text.clone()
        };
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let Some(search) = weak.upgrade() else { return };
            if call.is_cancelled() {
                return;
            }
            let opts = search.query.borrow().options;
            let apps = matches!(index, Index::Apps);
            if !apps && opts.semantic {
                let body = serde_json::json!({"method":"search","text":text,"page_size":PAGE_SIZE});
                let result = settings_core::assistant::call(body).await;
                if !call.is_cancelled() {
                    search.finish(
                        index,
                        &call,
                        result.ok().and_then(|raw| decode((raw,).to_variant())),
                    );
                }
                return;
            }
            let prepare = async {
                let bus = search.connection().await.ok()?;
                let state = Self::prepare(&bus, apps, !apps).await?;
                Some((bus, state))
            };
            let Either::Right((prepared, _)) = select(call.future(), Box::pin(prepare)).await
            else {
                return;
            };
            let Some((bus, state)) = prepared else {
                search.finish(index, &call, None);
                return;
            };
            let ready = if apps { state.apps } else { state.files };
            if !ready {
                // Changed replaces this call. Cancellation releases the timer
                // immediately. A vanished owner cannot leave a permanent wait.
                let timeout = glib::timeout_future(Duration::from_secs(30));
                if matches!(select(call.future(), timeout).await, Either::Right(_)) {
                    search.finish(index, &call, None);
                }
                return;
            }
            let (method, tag) = index.method();
            let mut body = serde_json::json!({"method":tag,"text":text,"page_size":PAGE_SIZE});
            if matches!(index, Index::Files) {
                body["include_hidden"] = opts.hidden.into();
                body["content"] = opts.content.into();
            }
            let body = body.to_string();
            let weak = Rc::downgrade(&search);
            let token = call.clone();
            bus.call(
                Some(NAME),
                PATH,
                NAME,
                method,
                Some(&(body,).to_variant()),
                Some(glib::VariantTy::new("(s)").unwrap()),
                gio::DBusCallFlags::NONE,
                2000,
                Some(&call),
                move |reply| {
                    if let Some(search) = weak.upgrade() {
                        search.finish(index, &token, reply.ok().and_then(decode));
                    }
                },
            );
        });
    }

    async fn connection(self: &Rc<Self>) -> Result<gio::DBusConnection, glib::Error> {
        let existing = self.bus.borrow().clone().filter(|bus| !bus.is_closed());
        if let Some(bus) = existing {
            return Ok(bus);
        }
        let bus = gio::bus_get_future(gio::BusType::Session).await?;
        if self.stopped.get() {
            return Err(glib::Error::new(
                gio::IOErrorEnum::Cancelled,
                "Search closed",
            ));
        }
        if self.bus.borrow().as_ref() != Some(&bus) {
            let weak = Rc::downgrade(self);
            drop(self.signals.borrow_mut().take());
            self.signals.replace(Some(bus.subscribe_to_signal(
                // Not Some(NAME): GLib resolves a well-known sender to whichever
                // connection owns it when the subscription is made, so naming it
                // here would bind this subscription to one provider process. The
                // provider is bus-activated and a second one takes over whenever
                // it is upgraded or dies, and an open search has to see the index
                // that one publishes. The interface and path already say who is
                // speaking: nothing else answers on them.
                None,
                Some(NAME),
                None,
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |gio::DBusSignalRef {
                          parameters,
                          signal_name,
                          ..
                      }| {
                    #[derive(Deserialize)]
                    struct Changed {
                        kind: String,
                    }
                    let Some((body,)) = parameters.get::<(String,)>() else {
                        return;
                    };
                    if signal_name == "IndexFailed" {
                        if let Some(search) = weak.upgrade() {
                            let index = match serde_json::from_str::<String>(&body).as_deref() {
                                Ok("apps") => Index::Apps,
                                Ok("files") => Index::Files,
                                _ => return,
                            };
                            let call = search.query.borrow_mut().results(index).call.clone();
                            if let Some(call) = call {
                                search.finish(index, &call, None)
                            }
                        }
                        return;
                    }
                    if signal_name != "Changed" {
                        return;
                    }
                    let Ok(changed) = serde_json::from_str::<Changed>(&body) else {
                        return;
                    };
                    if let Some(search) = weak.upgrade() {
                        match changed.kind.as_str() {
                            "apps" => search.request(Index::Apps),
                            "files" => search.request(Index::Files),
                            _ => {}
                        }
                    }
                },
            )));
            self.bus.replace(Some(bus.clone()));
        }
        Ok(bus)
    }

    fn finish(&self, index: Index, token: &gio::Cancellable, hits: Option<Vec<Hit>>) {
        {
            let mut query = self.query.borrow_mut();
            let results = query.results(index);
            if results.call.as_ref() != Some(token) {
                return;
            }
            if let Some(call) = results.call.take() {
                call.cancel();
            }
            results.pending = false;
            results.unavailable = hits.is_none();
            results.hits = hits.unwrap_or_default();
        }
        self.notify();
    }
}

fn decode(reply: glib::Variant) -> Option<Vec<Hit>> {
    let (body,) = reply.get::<(String,)>()?;
    if body.len() > 2 * 1024 * 1024 {
        return None;
    }
    let Reply::Search { hits } = serde_json::from_str(&body).ok()?;
    Some(
        hits.into_iter()
            .take(PAGE_SIZE)
            .filter(|hit| std::path::Path::new(&hit.path).is_absolute())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_primary_index_disables_the_query() {
        let search = Search::default();
        search.query.borrow_mut().files.unavailable = true;
        assert!(search.failed());
        search.query.borrow_mut().options.apps = true;
        assert!(!search.failed());
        search.query.borrow_mut().apps.unavailable = true;
        assert!(search.failed());
    }

    #[test]
    fn an_old_call_cannot_replace_the_current_group() {
        let search = Search::default();
        let old = gio::Cancellable::new();
        let current = gio::Cancellable::new();
        search.query.borrow_mut().files.call = Some(current.clone());
        search.query.borrow_mut().files.pending = true;
        search.finish(Index::Files, &old, None);
        search.results(|_, files| {
            assert!(files.pending);
            assert!(!files.unavailable);
        });

        let reply = (r#"{"reply":"search","hits":[{"path":"/home/test/report.txt","name":"report.txt","kind":"file"}]}"#,).to_variant();
        search.finish(Index::Files, &current, decode(reply));
        search.finish(Index::Files, &old, None);
        search.results(|_, files| {
            assert!(!files.pending);
            assert!(!files.unavailable);
            assert_eq!(files.hits[0].name, "report.txt");
        });
    }
}
