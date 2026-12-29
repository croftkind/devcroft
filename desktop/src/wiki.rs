use devcroft_protocol::v1::{
    DeleteWikiEntryRequest, DiffWikiEntryVersionRequest, GetWikiEntryRequest, GetWikiImageRequest,
    InspectWikiDraftRequest, ListWikiEntriesRequest, ListWikiEntryHistoryRequest,
    PutWikiImageRequest, RevertWikiEntryRequest, SearchWikiRequest, SubscribeWikiEventsRequest,
    UpsertWikiEntryRequest, WikiDraft, WikiEntry, WikiEntryConflict, WikiEntryDiff,
    WikiEntrySummary, WikiEntryVersion, WikiMutationResponse,
};
use nsh_core::prelude::*;
use prost::Message;
use tonic::{Code, Response, Status};

use crate::bridge::{EventEnvelopeDto, EventSubscription, call_host, call_host_retryable};

#[derive(JsObject)]
pub struct WikiSummaryDto {
    pub slug: String,
    pub title: String,
    pub tags: Vec<String>,
}

impl From<WikiEntrySummary> for WikiSummaryDto {
    fn from(value: WikiEntrySummary) -> Self {
        Self {
            slug: value.slug,
            title: value.title,
            tags: value.tags,
        }
    }
}

#[derive(JsObject)]
pub struct WikiEntryDto {
    pub summary: WikiSummaryDto,
    pub source: String,
    pub markdown: String,
    pub content_sha256: String,
    pub backlinks: Vec<WikiSummaryDto>,
}

impl From<WikiEntry> for WikiEntryDto {
    fn from(value: WikiEntry) -> Self {
        Self {
            summary: value.summary.unwrap_or_default().into(),
            source: value.source,
            markdown: value.markdown,
            content_sha256: value.content_sha256,
            backlinks: value.backlinks.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(JsObject)]
pub struct WikiMutationDto {
    pub commit_oid: String,
    pub entry: Option<WikiEntryDto>,
    pub conflict: bool,
}

#[derive(Clone, JsObject)]
pub struct WikiDraftDto {
    pub title: String,
    pub tags: Vec<String>,
    pub markdown: String,
}

#[derive(JsObject)]
pub struct WikiVersionDto {
    pub commit_oid: String,
    pub committed_at_ms: i64,
    pub change: String,
    pub author_kind: String,
    pub provider: String,
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub attempt_id: String,
    pub reverts_oid: String,
}

impl From<WikiEntryVersion> for WikiVersionDto {
    fn from(value: WikiEntryVersion) -> Self {
        Self {
            commit_oid: value.commit_oid,
            committed_at_ms: value.committed_at_ms,
            change: value.change,
            author_kind: value.author_kind,
            provider: value.provider,
            workspace_id: value.workspace_id,
            session_id: value.session_id,
            conversation_id: value.conversation_id,
            attempt_id: value.attempt_id,
            reverts_oid: value.reverts_oid,
        }
    }
}

#[derive(JsObject)]
pub struct WikiDiffDto {
    pub old_source: String,
    pub new_source: String,
}

impl From<WikiEntryDiff> for WikiDiffDto {
    fn from(value: WikiEntryDiff) -> Self {
        Self {
            old_source: value.old_source,
            new_source: value.new_source,
        }
    }
}

fn mutation(
    value: Result<Response<WikiMutationResponse>, Status>,
) -> Result<Response<WikiMutationDto>, Status> {
    match value {
        Ok(value) => {
            let result = value.into_inner();
            Ok(Response::new(WikiMutationDto {
                commit_oid: result.commit_oid,
                entry: result.entry.map(Into::into),
                conflict: false,
            }))
        }
        Err(error) => {
            if error.code() == Code::FailedPrecondition
                && let Ok(details) = WikiEntryConflict::decode(error.details())
                && details.stale
            {
                return Ok(Response::new(WikiMutationDto {
                    commit_oid: String::new(),
                    entry: details.current.map(Into::into),
                    conflict: true,
                }));
            }
            Err(error)
        }
    }
}

/// Global Wiki contents, history, and live updates.
#[module]
pub struct WikiHost;

#[module]
impl WikiHost {
    /// Lists entries, with an optional tag filter.
    pub async fn list(tag: String) -> Result<Vec<WikiSummaryDto>, String> {
        let reply = call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .list_entries(ListWikiEntriesRequest { tag })
                .await
        })
        .await?;
        Ok(reply.entries.into_iter().map(Into::into).collect())
    }

    /// Searches entry titles, Markdown, and tags.
    pub async fn search(
        query: String,
        tag: String,
        limit: u32,
    ) -> Result<Vec<WikiSummaryDto>, String> {
        let reply = call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .search_wiki(SearchWikiRequest { query, tag, limit })
                .await
        })
        .await?;
        Ok(reply.entries.into_iter().map(Into::into).collect())
    }

    /// Reads an entry and its backlinks.
    pub async fn get(slug: String) -> Result<Option<WikiEntryDto>, String> {
        call_host_retryable(move |client| async move {
            match client
                .wiki_service()
                .get_entry(GetWikiEntryRequest { slug })
                .await
            {
                Ok(reply) => Ok(reply.map(Some)),
                Err(error) if error.code() == Code::NotFound => Ok(Response::new(None)),
                Err(error) => Err(error),
            }
        })
        .await
        .map(|entry| entry.map(Into::into))
    }

    /// Parses raw Markdown or updates the structured frontmatter and body.
    pub async fn inspect(
        slug: String,
        source: String,
        draft: Option<WikiDraftDto>,
    ) -> Result<WikiEntryDto, String> {
        call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .inspect_draft(InspectWikiDraftRequest {
                    slug,
                    source,
                    draft: draft.map(|draft| WikiDraft {
                        title: draft.title,
                        tags: draft.tags,
                        markdown: draft.markdown,
                    }),
                })
                .await
        })
        .await
        .map(Into::into)
    }

    /// Commits a page if its disk hash still matches.
    pub async fn save(
        command_id: String,
        slug: String,
        source: String,
        expected_content_sha256: String,
    ) -> Result<WikiMutationDto, String> {
        call_host(move |client| async move {
            mutation(
                client
                    .wiki_service()
                    .upsert_entry(UpsertWikiEntryRequest {
                        command_id,
                        slug,
                        source,
                        expected_content_sha256,
                    })
                    .await,
            )
        })
        .await
    }

    /// Commits removal of a page if its disk hash still matches.
    pub async fn delete(
        command_id: String,
        slug: String,
        expected_content_sha256: String,
    ) -> Result<WikiMutationDto, String> {
        call_host(move |client| async move {
            mutation(
                client
                    .wiki_service()
                    .delete_entry(DeleteWikiEntryRequest {
                        command_id,
                        slug,
                        expected_content_sha256,
                    })
                    .await,
            )
        })
        .await
    }

    /// Lists version history and attribution for a page.
    pub async fn history(slug: String) -> Result<Vec<WikiVersionDto>, String> {
        let reply = call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .list_entry_history(ListWikiEntryHistoryRequest { slug })
                .await
        })
        .await?;
        Ok(reply.versions.into_iter().map(Into::into).collect())
    }

    /// Loads the before and after Markdown for a commit.
    pub async fn diff(slug: String, commit_oid: String) -> Result<WikiDiffDto, String> {
        call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .diff_entry_version(DiffWikiEntryVersionRequest { slug, commit_oid })
                .await
        })
        .await
        .map(Into::into)
    }

    /// Applies a historical version as a new commit.
    pub async fn revert(
        command_id: String,
        slug: String,
        commit_oid: String,
        undo_change: bool,
        expected_content_sha256: String,
    ) -> Result<WikiMutationDto, String> {
        call_host(move |client| async move {
            mutation(
                client
                    .wiki_service()
                    .revert_entry(RevertWikiEntryRequest {
                        command_id,
                        slug,
                        commit_oid,
                        undo_change,
                        expected_content_sha256,
                    })
                    .await,
            )
        })
        .await
    }

    /// Stores a content-addressed Wiki image.
    pub async fn put_image(base64: String) -> Result<String, String> {
        let content = crate::media::decode_image(base64).await?;
        call_host(move |client| async move {
            client
                .wiki_service()
                .put_image(PutWikiImageRequest { content })
                .await
        })
        .await
        .map(|reply| reply.name)
    }

    /// Loads an image as a data URL for the native editor.
    pub async fn image(name: String) -> Result<String, String> {
        let image = call_host_retryable(move |client| async move {
            client
                .wiki_service()
                .get_image(GetWikiImageRequest { name })
                .await
        })
        .await?;
        crate::media::image_url(image.mime_type, image.content).await
    }

    /// Subscribes to Wiki changes until the stream is closed.
    pub async fn subscribe(
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        EventSubscription::subscribe(
            move |client| async move {
                client
                    .wiki_service()
                    .subscribe_wiki_events(SubscribeWikiEventsRequest {})
                    .await
            },
            on_event,
            on_error,
        )
        .await
    }
}
