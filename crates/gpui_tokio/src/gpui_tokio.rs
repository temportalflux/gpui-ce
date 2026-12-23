//! Utilities for integrating tokio into gpui.
//!
//! ```ignore
//! gpui::application().run(move |cx| {
//!   gpui_tokio::init(cx, gpui_tokio::default_runtime());
//!
//!   cx.background_spawn(gpui_tokio::wrap(cx, async {
//!     // this wont panic, since `wrap` ensures that this closure has access to the runtime!
//!     tokio::spawn_blocking(async {
//!       println!("hello tokio");
//!     });
//!   })).detach();
//! });
//! ```
#![warn(missing_docs)]

use gpui::{Entity, Task, context::*};
use std::future::Future;
use tokio::task::JoinHandle;
use tokio_util::context::TokioContext;

pub use tokio::task::JoinError;

/// Builds a tokio runtime with 2 worker threads.
pub fn default_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        // Since gpui has two executors, let's try to keep our footprint small
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio")
}

/// Creates the entity from a tokio runtime or handle.
pub fn init<C, T>(cx: &mut C, tokio: T)
where
    C: AppContextGlobal + AppContextEntity,
    Tokio: From<T>,
{
    let entity = cx.new(|_| Tokio::from(tokio));
    cx.insert_global_by_type(entity);
}

/// Wraps a future in a [TokioContext] so that logic which accesses the static context within the future finds the runtime wrapped by this struct.
pub fn wrap<C: AppContextGlobal + AppContextEntity, Fut>(cx: &C, f: Fut) -> TokioContext<Fut> {
    TokioContext::new(f, Tokio::handle(cx))
}

/// Spawns the provided future on the runtime assigned to [Tokio] during application initialization.
/// All contents of the future will have access to the runtime as if it the application was running with `#[tokio::main]`.
/// This is equivalent to [tokio::spawn].
pub fn spawn<C, Fut, R>(cx: &C, f: Fut) -> JoinHandle<R>
where
    C: AppContextEntity + AppContextTask + AppContextGlobal,
    Fut: Future<Output = R> + Send + 'static,
    R: Send + 'static,
{
    let handle = Tokio::handle(cx);
    handle.spawn(TokioContext::new(f, handle.clone()))
}

/// Wrapper for [tokio] runtime, stored as a global-entity in gpui.
pub struct Tokio {
    owned_runtime: Option<tokio::runtime::Runtime>,
    handle: tokio::runtime::Handle,
}

impl Drop for Tokio {
    fn drop(&mut self) {
        if let Some(runtime) = self.owned_runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl From<tokio::runtime::Runtime> for Tokio {
    fn from(runtime: tokio::runtime::Runtime) -> Self {
        let handle = runtime.handle().clone();
        Self {
            owned_runtime: Some(runtime),
            handle,
        }
    }
}

impl From<tokio::runtime::Handle> for Tokio {
    fn from(handle: tokio::runtime::Handle) -> Self {
        Self {
            owned_runtime: None,
            handle,
        }
    }
}

impl Tokio {
    fn get_global<C: AppContextGlobal>(cx: &C) -> Entity<Self> {
        cx
        .get_global_by_type::<Self>()
        .expect("gpui::tokio is not initialized, you should call gpui::tokio::Tokio::init(&mut App) during startup.")
    }

    /// Returns the tokio handle to the runtime this global refers to.
    pub fn handle<C: AppContextGlobal + AppContextEntity>(cx: &C) -> tokio::runtime::Handle {
        let entity = Self::get_global(cx);
        entity.read_with(cx, |tokio, _| tokio.handle.clone())
    }
}

/// Extension trait for [JoinHandle] to provide interop with gpui [Task].
pub trait TokioHandleExt {
    /// The output of the tokio task.
    type Output;
    /// Converts a [JoinHandle] to a [Task] by awaiting it on the [background executor](AppContextTask::background_spawn).
    fn into_task(self, cx: &impl AppContextTask) -> Task<Result<Self::Output, JoinError>>;
}
impl<T> TokioHandleExt for JoinHandle<T>
where
    T: Send + 'static,
{
    type Output = T;
    fn into_task(self, cx: &impl AppContextTask) -> Task<Result<Self::Output, JoinError>> {
        let abort_handle = self.abort_handle();
        let cancel = gpui_util::defer(move || {
            abort_handle.abort();
        });
        cx.background_spawn(async move {
            let result = self.await;
            drop(cancel);
            result
        })
    }
}
