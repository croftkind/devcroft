use devcroft_client::{DEFAULT_RPC_TIMEOUT, HostClient, Paths};
use devcroft_protocol::HostInfo;
use devcroft_protocol::v1::EventEnvelope;
use nsh_core::prelude::*;
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tokio_stream::StreamExt;
use tonic::{Code, Response, Status};

struct CachedHostClient<C = HostClient> {
    socket: PathBuf,
    client: C,
    generation: u64,
}

struct HostClientCache<C = HostClient> {
    next_generation: u64,
    current: Option<CachedHostClient<C>>,
}

impl<C> Default for HostClientCache<C> {
    fn default() -> Self {
        Self {
            next_generation: 0,
            current: None,
        }
    }
}

impl<C: Clone> HostClientCache<C> {
    fn get(&self, socket: &Path) -> Option<(C, u64)> {
        self.current
            .as_ref()
            .filter(|cached| cached.socket == socket)
            .map(|cached| (cached.client.clone(), cached.generation))
    }

    fn store(&mut self, socket: PathBuf, client: C) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.current = Some(CachedHostClient {
            socket,
            client,
            generation,
        });
        generation
    }

    fn invalidate(&mut self) {
        self.current = None;
    }

    fn invalidate_if_generation(&mut self, generation: u64) {
        if self
            .current
            .as_ref()
            .is_some_and(|cached| cached.generation == generation)
        {
            self.current = None;
        }
    }
}

static SHARED_HOST_CLIENT: OnceLock<std::sync::Mutex<HostClientCache>> = OnceLock::new();
static CONNECT_FLIGHT: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static CACHED_PATHS: OnceLock<std::sync::Mutex<Option<Paths>>> = OnceLock::new();

fn shared_client_slot() -> &'static std::sync::Mutex<HostClientCache> {
    SHARED_HOST_CLIENT.get_or_init(|| std::sync::Mutex::new(HostClientCache::default()))
}

fn connect_flight_lock() -> &'static tokio::sync::Mutex<()> {
    CONNECT_FLIGHT.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn cached_paths() -> Result<Paths, String> {
    let slot = CACHED_PATHS.get_or_init(|| std::sync::Mutex::new(None));
    if let Some(paths) = slot.lock().expect("paths cache lock").clone() {
        return Ok(paths);
    }
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    *slot.lock().expect("paths cache lock") = Some(paths.clone());
    Ok(paths)
}

pub fn invalidate_cached_paths() {
    if let Some(slot) = CACHED_PATHS.get() {
        *slot.lock().expect("paths cache lock") = None;
    }
}

pub fn invalidate_cached_client() {
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .invalidate();
}

pub fn invalidate_cached_client_if_generation(generation: u64) {
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .invalidate_if_generation(generation);
}

pub async fn connect_client_async() -> Result<(HostClient, HostInfo), String> {
    let paths = cached_paths()?;
    let _flight = connect_flight_lock().lock().await;
    let (client, info) = devcroft_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .store(paths.socket, client.clone());
    Ok((client, info))
}

pub async fn connect_existing_async() -> Result<Option<(HostClient, u64)>, String> {
    let paths = cached_paths()?;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(Some(cached));
    }
    let _flight = connect_flight_lock().lock().await;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(Some(cached));
    }
    let client = HostClient::connect_existing(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    let Some(client) = client else {
        return Ok(None);
    };
    client.hello().await.map_err(|error| format!("{error:#}"))?;
    let generation = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .store(paths.socket, client.clone());
    Ok(Some((client, generation)))
}

pub async fn client_with_generation_async() -> Result<(HostClient, u64), String> {
    let paths = cached_paths()?;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(cached);
    }
    let _flight = connect_flight_lock().lock().await;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(cached);
    }
    let (client, _) = devcroft_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    let generation = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .store(paths.socket, client.clone());
    Ok((client, generation))
}

pub(crate) fn rpc_error(error: Status) -> String {
    if error.code() == Code::Unimplemented {
        return "This Devcroft host is out of date. Restart the host and reopen the app.".into();
    }
    let message = error.message().trim();
    if message.is_empty() {
        error.code().description().to_owned()
    } else {
        message.to_owned()
    }
}

fn is_transport_error(status: &Status) -> bool {
    status.code() == Code::Unavailable
}

// Bound connection setup as well as the RPC. A stale failure must never clear a
// replacement connection installed by another request.
async fn attempt<T, F>(
    timeout: Duration,
    request: impl FnOnce(HostClient) -> F,
) -> Result<(T, u64), Status>
where
    F: Future<Output = Result<Response<T>, Status>>,
{
    let mut generation = None;
    let result = tokio::time::timeout(timeout, async {
        let (client, id) = client_with_generation_async()
            .await
            .map_err(Status::internal)?;
        generation = Some(id);
        let response = request(client).await?;
        Ok((response.into_inner(), id))
    })
    .await;
    if let Some(id) = generation
        && (result.is_err() || matches!(&result, Ok(Err(status)) if is_transport_error(status)))
    {
        invalidate_cached_client_if_generation(id);
    }
    result.unwrap_or_else(|_| Err(Status::deadline_exceeded("Host request timed out")))
}

pub(crate) async fn call_host<T, F>(
    request: impl FnOnce(HostClient) -> F + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<Response<T>, Status>> + Send + 'static,
{
    call_host_with_timeout(DEFAULT_RPC_TIMEOUT, request).await
}

pub(crate) async fn call_host_with_timeout<T, F>(
    timeout: Duration,
    request: impl FnOnce(HostClient) -> F + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<Response<T>, Status>> + Send + 'static,
{
    background(attempt(timeout, request))
        .await
        .map_err(|error| format!("host worker: {error}"))?
        .map(|(value, _)| value)
        .map_err(rpc_error)
}

/// Only idempotent reads may replay after the host connection is replaced.
pub(crate) async fn call_host_retryable<T, F>(
    request: impl FnOnce(HostClient) -> F + Clone + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<Response<T>, Status>> + Send + 'static,
{
    background(async move {
        match attempt(DEFAULT_RPC_TIMEOUT, request.clone()).await {
            Err(error) if is_transport_error(&error) => attempt(DEFAULT_RPC_TIMEOUT, request).await,
            result => result,
        }
    })
    .await
    .map_err(|error| format!("host worker: {error}"))?
    .map(|(value, _)| value)
    .map_err(rpc_error)
}

#[derive(JsObject)]
pub struct EventEnvelopeDto {
    pub seq: i64,
    pub scope: String,
    pub kind: String,
    pub payload_json: String,
    pub resnapshot_required: bool,
}

/// Active event stream subscription. Call `close()` to cancel.
#[class(interface)]
pub struct EventSubscription {
    task: Option<Spawned<()>>,
}

impl EventSubscription {
    pub(crate) async fn subscribe<F>(
        request: impl FnOnce(HostClient) -> F + Send + 'static,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<Self, String>
    where
        F: Future<Output = Result<Response<tonic::Streaming<EventEnvelope>>, Status>>
            + Send
            + 'static,
    {
        let (stream, generation) = background(attempt(DEFAULT_RPC_TIMEOUT, request))
            .await
            .map_err(|error| format!("host worker: {error}"))?
            .map_err(rpc_error)?;
        let task = spawn(async move {
            let message = forward_events(
                stream,
                |event| on_event.post(event),
                || invalidate_cached_client_if_generation(generation),
            )
            .await;
            on_error.post(message);
        });
        Ok(Self { task: Some(task) })
    }
}

// Invalidate before notifying the subscriber so its reconnect sees a fresh client.
async fn forward_events(
    mut stream: impl tokio_stream::Stream<Item = Result<EventEnvelope, Status>> + Unpin,
    mut on_event: impl FnMut(EventEnvelopeDto),
    disconnect: impl FnOnce(),
) -> String {
    let status = loop {
        match stream.next().await {
            Some(Ok(env)) => on_event(env.into()),
            Some(Err(error)) => break error,
            None => break Status::unavailable("stream_closed"),
        }
    };
    if is_transport_error(&status) {
        disconnect();
    }
    rpc_error(status)
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}

#[class]
impl EventSubscription {
    /// Cancels the active host event stream subscription.
    pub fn close(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}

impl From<EventEnvelope> for EventEnvelopeDto {
    fn from(env: EventEnvelope) -> Self {
        Self {
            seq: env.seq,
            scope: env.scope,
            kind: env.kind,
            payload_json: env.payload_json,
            resnapshot_required: env.resnapshot_required,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HostClientCache, is_transport_error};
    use std::path::PathBuf;

    #[test]
    fn cache_hits_for_matching_socket_and_misses_when_socket_changes() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket_a = PathBuf::from("/tmp/devcroft-a.sock");
        let socket_b = PathBuf::from("/tmp/devcroft-b.sock");

        let gen1 = cache.store(socket_a.clone(), "client-a");
        assert_eq!(cache.get(&socket_a), Some(("client-a", gen1)));
        assert_eq!(cache.get(&socket_a), Some(("client-a", gen1)));
        assert_eq!(cache.get(&socket_b), None);

        let gen2 = cache.store(socket_b.clone(), "client-b");
        assert!(gen2 > gen1);
        assert_eq!(cache.get(&socket_a), None);
        assert_eq!(cache.get(&socket_b), Some(("client-b", gen2)));
    }

    #[test]
    fn generation_guarded_invalidation_ignores_stale_generation_and_clears_matching() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket = PathBuf::from("/tmp/devcroft.sock");

        let old_gen = cache.store(socket.clone(), "client-1");
        let new_gen = cache.store(socket.clone(), "client-2");
        assert!(new_gen > old_gen);

        cache.invalidate_if_generation(old_gen);
        assert_eq!(cache.get(&socket), Some(("client-2", new_gen)));

        cache.invalidate_if_generation(new_gen);
        assert_eq!(cache.get(&socket), None);
    }

    #[test]
    fn unconditional_invalidation_clears_slot_and_preserves_monotonic_generation() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket = PathBuf::from("/tmp/devcroft.sock");

        let gen1 = cache.store(socket.clone(), "client-1");
        cache.invalidate();
        assert_eq!(cache.get(&socket), None);

        let gen2 = cache.store(socket.clone(), "client-2");
        assert!(gen2 > gen1);
        assert_eq!(cache.get(&socket), Some(("client-2", gen2)));
    }

    #[test]
    fn stream_closure_and_transport_failure_evict_only_the_disconnected_client() {
        use futures_util::FutureExt;
        use tonic::Status;

        for (failure, expected, evicted) in [
            (None, "stream_closed", true),
            (Some(Status::unavailable("offline")), "offline", true),
            (Some(Status::permission_denied("denied")), "denied", false),
        ] {
            let socket = PathBuf::from("/tmp/devcroft.sock");
            let mut cache = HostClientCache::default();
            let generation = cache.store(socket.clone(), "client");
            let event = super::EventEnvelope {
                seq: 42,
                ..Default::default()
            };
            let stream = tokio_stream::iter([Ok(event)].into_iter().chain(failure.map(Err)));
            let mut received = vec![];
            let message = super::forward_events(
                stream,
                |event| received.push(event.seq),
                || cache.invalidate_if_generation(generation),
            )
            .now_or_never()
            .unwrap();
            assert_eq!(received, [42]);
            assert_eq!(message, expected);
            assert_eq!(cache.get(&socket).is_none(), evicted);
        }
    }

    #[test]
    fn transport_detection_uses_codes_even_without_a_message() {
        use tonic::Status;
        assert!(is_transport_error(&Status::unavailable("")));
        assert!(!is_transport_error(&Status::invalid_argument(
            "connection refused: unavailable"
        )));
        assert_eq!(
            super::rpc_error(Status::not_found("  ")),
            tonic::Code::NotFound.description()
        );
        assert!(super::rpc_error(Status::unimplemented("")).contains("out of date"));
    }
}
