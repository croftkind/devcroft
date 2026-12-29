use crate::bridge::{call_host, call_host_retryable};
use devcroft_protocol::v1::{
    CreateEntryRequest, DeleteEntryRequest, FileEntry, FileScope, FileSearchMatch,
    ListFilesRequest, ReadFileRequest, RenameEntryRequest, SaveFileRequest, SearchFilesRequest,
    WorkspaceFileRef,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct FileEntryDto {
    pub rel_path: String,
    pub is_dir: bool,
    pub size_bytes: i64,
}

impl From<FileEntry> for FileEntryDto {
    fn from(entry: FileEntry) -> Self {
        Self {
            rel_path: entry.rel_path,
            is_dir: entry.is_dir,
            size_bytes: entry.size_bytes,
        }
    }
}

#[derive(JsObject)]
pub struct ListFilesResultDto {
    pub entries: Vec<FileEntryDto>,
    pub truncated: bool,
    pub read_only: bool,
    pub locked_by_attempt_id: String,
    pub locked_by_conversation_id: String,
}

#[derive(JsObject)]
pub struct FileSearchMatchDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub rel_path: String,
    pub line_number: i32,
    pub line_text: String,
}

impl From<FileSearchMatch> for FileSearchMatchDto {
    fn from(m: FileSearchMatch) -> Self {
        Self {
            workspace_repo_id: m.workspace_repo_id,
            repo_name: m.repo_name,
            rel_path: m.rel_path,
            line_number: m.line_number,
            line_text: m.line_text,
        }
    }
}

#[derive(JsObject)]
pub struct SearchFilesResultDto {
    pub matches: Vec<FileSearchMatchDto>,
    pub truncated: bool,
}

#[derive(JsObject)]
pub struct CreateEntryResultDto {
    pub rel_path: String,
    pub is_dir: bool,
}

#[derive(JsObject)]
pub struct RenameEntryResultDto {
    pub rel_path: String,
}

#[derive(JsObject)]
pub struct DeleteEntryResultDto {
    pub rel_path: String,
    pub deleted: bool,
}

#[derive(JsObject)]
pub struct ReadFileResultDto {
    pub rel_path: String,
    pub content: String,
    pub content_sha256: String,
    pub read_only: bool,
    pub locked_by_attempt_id: String,
    pub locked_by_conversation_id: String,
}

#[derive(JsObject)]
pub struct SaveFileInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub content: String,
    pub expected_content_sha256: String,
}

#[derive(JsObject)]
pub struct SaveFileResultDto {
    pub rel_path: String,
    pub content_sha256: String,
}

fn parse_file_scope(scope: &str) -> i32 {
    match scope {
        "session_repo" => FileScope::SessionRepo as i32,
        "workspace_root" => FileScope::WorkspaceRoot as i32,
        _ => FileScope::Unspecified as i32,
    }
}

#[derive(JsObject)]
pub struct ContentListFilesInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_prefix: String,
    pub max_entries: Option<i32>,
    pub query: Option<String>,
}

#[derive(JsObject)]
pub struct ContentSearchFilesInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub query: String,
    pub case_sensitive: Option<bool>,
    pub max_matches: Option<i32>,
}

#[derive(JsObject)]
pub struct ContentCreateEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub initial_content: Option<String>,
}

#[derive(JsObject)]
pub struct ContentRenameEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub from_rel_path: String,
    pub new_rel_path: String,
}

#[derive(JsObject)]
pub struct ContentDeleteEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub recursive: bool,
}

#[derive(JsObject)]
pub struct ContentReadFileInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
}

pub(super) async fn list_files(input: ContentListFilesInput) -> Result<ListFilesResultDto, String> {
    let ContentListFilesInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        rel_prefix,
        max_entries,
        query,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host_retryable(move |client| async move {
        client
            .file_service()
            .list_files(ListFilesRequest {
                workspace_id,
                scope: scope_val,
                session_id,
                workspace_repo_id,
                rel_prefix,
                max_entries: max_entries.unwrap_or(1000),
                query: query.unwrap_or_default(),
            })
            .await
    })
    .await?;
    Ok(ListFilesResultDto {
        entries: resp.entries.into_iter().map(FileEntryDto::from).collect(),
        truncated: resp.truncated,
        read_only: resp.read_only,
        locked_by_attempt_id: resp.locked_by_attempt_id,
        locked_by_conversation_id: resp.locked_by_conversation_id,
    })
}

pub(super) async fn search_files(
    input: ContentSearchFilesInput,
) -> Result<SearchFilesResultDto, String> {
    let ContentSearchFilesInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        query,
        case_sensitive,
        max_matches,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host_retryable(move |client| async move {
        client
            .file_service()
            .search_files(SearchFilesRequest {
                workspace_id,
                scope: scope_val,
                session_id,
                workspace_repo_id,
                query,
                case_sensitive: case_sensitive.unwrap_or(false),
                max_matches: max_matches.unwrap_or(200),
            })
            .await
    })
    .await?;
    Ok(SearchFilesResultDto {
        matches: resp
            .matches
            .into_iter()
            .map(FileSearchMatchDto::from)
            .collect(),
        truncated: resp.truncated,
    })
}

pub(super) async fn create_entry(
    input: ContentCreateEntryInput,
) -> Result<CreateEntryResultDto, String> {
    let ContentCreateEntryInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        rel_path,
        is_dir,
        initial_content,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host(move |client| async move {
        client
            .file_service()
            .create_entry(CreateEntryRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_path,
                }),
                is_dir,
                initial_content: initial_content.unwrap_or_default().into_bytes(),
            })
            .await
    })
    .await?;
    Ok(CreateEntryResultDto {
        rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
        is_dir: resp.is_dir,
    })
}

pub(super) async fn rename_entry(
    input: ContentRenameEntryInput,
) -> Result<RenameEntryResultDto, String> {
    let ContentRenameEntryInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        from_rel_path,
        new_rel_path,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host(move |client| async move {
        client
            .file_service()
            .rename_entry(RenameEntryRequest {
                from_ref: Some(WorkspaceFileRef {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_path: from_rel_path,
                }),
                new_rel_path,
            })
            .await
    })
    .await?;
    Ok(RenameEntryResultDto {
        rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
    })
}

pub(super) async fn delete_entry(
    input: ContentDeleteEntryInput,
) -> Result<DeleteEntryResultDto, String> {
    let ContentDeleteEntryInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        rel_path,
        recursive,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host(move |client| async move {
        client
            .file_service()
            .delete_entry(DeleteEntryRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_path,
                }),
                recursive,
            })
            .await
    })
    .await?;
    Ok(DeleteEntryResultDto {
        rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
        deleted: resp.deleted,
    })
}

pub(super) async fn read_file(input: ContentReadFileInput) -> Result<ReadFileResultDto, String> {
    let ContentReadFileInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        rel_path,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host_retryable(move |client| async move {
        client
            .file_service()
            .read_file(ReadFileRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_path,
                }),
            })
            .await
    })
    .await?;
    let text = String::from_utf8(resp.content)
        .map_err(|_| "file contains non-UTF-8 binary data".to_owned())?;
    Ok(ReadFileResultDto {
        rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
        content: text,
        content_sha256: resp.content_sha256,
        read_only: resp.read_only,
        locked_by_attempt_id: resp.locked_by_attempt_id,
        locked_by_conversation_id: resp.locked_by_conversation_id,
    })
}

pub(super) async fn save_file(input: SaveFileInput) -> Result<SaveFileResultDto, String> {
    let SaveFileInput {
        workspace_id,
        scope,
        session_id,
        workspace_repo_id,
        rel_path,
        content,
        expected_content_sha256,
    } = input;
    let scope_val = parse_file_scope(&scope);
    let resp = call_host(move |client| async move {
        client
            .file_service()
            .save_file(SaveFileRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_path,
                }),
                content: content.into_bytes(),
                expected_content_sha256,
            })
            .await
    })
    .await?;
    Ok(SaveFileResultDto {
        rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
        content_sha256: resp.content_sha256,
    })
}
