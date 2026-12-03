use std::{pin::Pin, sync::Arc};

use devcroft_next_protocol::v1::{
    DeleteWikiEntryRequest, DiffWikiEntryVersionRequest, EventEnvelope, GetWikiEntryRequest,
    GetWikiImageRequest, InspectWikiDraftRequest, ListWikiEntriesRequest,
    ListWikiEntryHistoryRequest, PutWikiImageRequest, RevertWikiEntryRequest, SearchWikiRequest,
    SubscribeWikiEventsRequest, UpsertWikiEntryRequest, WikiEntriesResponse, WikiEntry,
    WikiEntryConflict, WikiEntryDiff, WikiEntryHistoryResponse, WikiImage, WikiMutationResponse,
    wiki_service_server::WikiService,
};
use futures_core::Stream;
use prost::Message;
use tokio::sync::broadcast::error::RecvError;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Request, Response, Status};

use crate::error::HostError;

use super::{WIKI_SCOPE, WikiManager, WikiWriteError};

pub(crate) struct WikiServiceImpl(pub Arc<WikiManager>);

impl From<WikiWriteError> for Status {
    fn from(error: WikiWriteError) -> Self {
        match error {
            WikiWriteError::Host(error) => error.into(),
            WikiWriteError::Conflict(current) => {
                let current = current.map(|entry| WikiEntry {
                    summary: entry.summary,
                    source: entry.source,
                    content_sha256: entry.content_sha256,
                    ..Default::default()
                });
                let details = WikiEntryConflict {
                    current,
                    stale: true,
                };
                Status::with_details(
                    Code::FailedPrecondition,
                    "This Wiki entry changed on disk.",
                    details.encode_to_vec().into(),
                )
            }
        }
    }
}

async fn call<T, E>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<Response<T>, Status>
where
    T: Send + 'static,
    E: Into<Status> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Status::internal(error.to_string()))?
        .map(Response::new)
        .map_err(Into::into)
}

#[tonic::async_trait]
impl WikiService for WikiServiceImpl {
    async fn list_entries(
        &self,
        req: Request<ListWikiEntriesRequest>,
    ) -> Result<Response<WikiEntriesResponse>, Status> {
        let wiki = self.0.clone();
        call(move || {
            Ok::<_, HostError>(WikiEntriesResponse {
                entries: wiki.list(&req.into_inner().tag)?,
            })
        })
        .await
    }

    async fn search_wiki(
        &self,
        req: Request<SearchWikiRequest>,
    ) -> Result<Response<WikiEntriesResponse>, Status> {
        let wiki = self.0.clone();
        let req = req.into_inner();
        call(move || {
            Ok::<_, HostError>(WikiEntriesResponse {
                entries: wiki.search(&req.query, &req.tag, req.limit)?,
            })
        })
        .await
    }

    async fn get_entry(
        &self,
        req: Request<GetWikiEntryRequest>,
    ) -> Result<Response<WikiEntry>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.get(&req.into_inner().slug)).await
    }

    async fn upsert_entry(
        &self,
        req: Request<UpsertWikiEntryRequest>,
    ) -> Result<Response<WikiMutationResponse>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.upsert(req.into_inner())).await
    }

    async fn delete_entry(
        &self,
        req: Request<DeleteWikiEntryRequest>,
    ) -> Result<Response<WikiMutationResponse>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.delete(req.into_inner())).await
    }

    async fn list_entry_history(
        &self,
        req: Request<ListWikiEntryHistoryRequest>,
    ) -> Result<Response<WikiEntryHistoryResponse>, Status> {
        let wiki = self.0.clone();
        call(move || {
            Ok::<_, HostError>(WikiEntryHistoryResponse {
                versions: wiki.history(&req.into_inner().slug)?,
            })
        })
        .await
    }

    async fn diff_entry_version(
        &self,
        req: Request<DiffWikiEntryVersionRequest>,
    ) -> Result<Response<WikiEntryDiff>, Status> {
        let wiki = self.0.clone();
        let req = req.into_inner();
        call(move || wiki.diff(&req.slug, &req.commit_oid)).await
    }

    async fn revert_entry(
        &self,
        req: Request<RevertWikiEntryRequest>,
    ) -> Result<Response<WikiMutationResponse>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.revert(req.into_inner())).await
    }

    async fn inspect_draft(
        &self,
        req: Request<InspectWikiDraftRequest>,
    ) -> Result<Response<WikiEntry>, Status> {
        call(move || WikiManager::inspect(req.into_inner())).await
    }

    async fn put_image(
        &self,
        req: Request<PutWikiImageRequest>,
    ) -> Result<Response<WikiImage>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.put_image(req.into_inner().content)).await
    }

    async fn get_image(
        &self,
        req: Request<GetWikiImageRequest>,
    ) -> Result<Response<WikiImage>, Status> {
        let wiki = self.0.clone();
        call(move || wiki.get_image(&req.into_inner().name)).await
    }

    type SubscribeWikiEventsStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send>>;

    async fn subscribe_wiki_events(
        &self,
        _: Request<SubscribeWikiEventsRequest>,
    ) -> Result<Response<Self::SubscribeWikiEventsStream>, Status> {
        let mut events = self.0.events.subscribe_host();
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        let resnapshot = || EventEnvelope {
            scope: WIKI_SCOPE.into(),
            resnapshot_required: true,
            ..Default::default()
        };
        tokio::spawn(async move {
            if tx.send(Ok(resnapshot())).await.is_err() {
                return;
            }
            loop {
                let event = tokio::select! {
                    _ = tx.closed() => break,
                    event = events.recv() => match event {
                        Ok(event) if event.scope == WIKI_SCOPE => event,
                        Ok(_) => continue,
                        Err(RecvError::Lagged(_)) => resnapshot(),
                        Err(RecvError::Closed) => break,
                    },
                };
                if tx.send(Ok(event)).await.is_err() {
                    break;
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}
