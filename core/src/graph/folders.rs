use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use super::http::{
    DEFAULT_TIMEOUT, GraphClient, GraphError, check_status, classify_status, encode_path_segment,
};
use crate::mail::FolderRole;

const FOLDER_SELECT: &str =
    "id,displayName,parentFolderId,childFolderCount,unreadItemCount,totalItemCount";
const MAX_FOLDER_PAGES: usize = 200;
const MAX_FOLDERS: usize = 1_000;
const MAX_MESSAGE_OP_ROUNDS: usize = 500;
const GRAPH_BATCH_LIMIT: usize = 20;

const WELL_KNOWN_FOLDERS: [(&str, FolderRole); 6] = [
    ("inbox", FolderRole::Inbox),
    ("sentitems", FolderRole::Sent),
    ("drafts", FolderRole::Drafts),
    ("deleteditems", FolderRole::Trash),
    ("junkemail", FolderRole::Junk),
    ("archive", FolderRole::Archive),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphFolder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub role: FolderRole,
    pub unread: u32,
    pub total: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFolder {
    id: String,
    #[serde(default)]
    display_name: String,
    parent_folder_id: Option<String>,
    #[serde(default)]
    child_folder_count: u32,
    #[serde(default)]
    unread_item_count: u32,
    #[serde(default)]
    total_item_count: u32,
}

#[derive(Deserialize)]
struct FolderListPage {
    #[serde(default)]
    value: Vec<RawFolder>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Deserialize)]
struct BatchResponse {
    #[serde(default)]
    responses: Vec<BatchSubResponse>,
}

#[derive(Deserialize)]
struct BatchSubResponse {
    id: String,
    status: u16,
    #[serde(default)]
    headers: Option<HashMap<String, String>>,
    #[serde(default)]
    body: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct BatchFolderBody {
    id: Option<String>,
}

#[derive(Deserialize)]
struct MessageIdPage {
    #[serde(default)]
    value: Vec<BatchFolderBody>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFolderCounts {
    #[serde(default)]
    unread_item_count: u32,
    #[serde(default)]
    total_item_count: u32,
}

impl GraphClient {
    /// Lightweight single-folder `(unread, total)` query used by fast inbox
    /// rounds without listing the entire folder tree.
    pub(crate) async fn folder_counts(&self, folder_id: &str) -> Result<(u32, u32), GraphError> {
        let encoded = encode_path_segment(folder_id);
        let url = self.endpoint(&format!(
            "/me/mailFolders/{encoded}?$select=unreadItemCount,totalItemCount"
        ))?;
        let counts: RawFolderCounts = self.get_json(&url).await?;
        Ok((counts.unread_item_count, counts.total_item_count))
    }

    /// Lists all mail folders (top-level + nested child folders) and resolves
    /// well-known folder roles reliably on Microsoft Graph v1.0.
    pub(crate) async fn list_folders(&self) -> Result<Vec<GraphFolder>, GraphError> {
        let well_known_roles = self.resolve_well_known_roles().await?;
        let mut raw_folders = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::new();
        let mut pages = 0usize;

        let root_url =
            self.endpoint(&format!("/me/mailFolders?$select={FOLDER_SELECT}&$top=100"))?;
        self.collect_folder_pages(
            root_url,
            &mut raw_folders,
            &mut seen,
            &mut queue,
            &mut pages,
        )
        .await?;

        while let Some(parent_id) = queue.pop_front() {
            if raw_folders.len() >= MAX_FOLDERS || pages >= MAX_FOLDER_PAGES {
                break;
            }
            let encoded = encode_path_segment(&parent_id);
            let child_url = self.endpoint(&format!(
                "/me/mailFolders/{encoded}/childFolders?$select={FOLDER_SELECT}&$top=100"
            ))?;
            self.collect_folder_pages(
                child_url,
                &mut raw_folders,
                &mut seen,
                &mut queue,
                &mut pages,
            )
            .await?;
        }

        let known_ids: HashSet<String> = raw_folders.iter().map(|f| f.id.clone()).collect();
        let folders = raw_folders
            .into_iter()
            .map(|raw| {
                let role = well_known_roles
                    .get(&raw.id)
                    .copied()
                    .unwrap_or(FolderRole::Other);
                let parent_id = raw
                    .parent_folder_id
                    .filter(|pid| pid != &raw.id && known_ids.contains(pid));
                GraphFolder {
                    id: raw.id,
                    parent_id,
                    name: raw.display_name,
                    role,
                    unread: raw.unread_item_count,
                    total: raw.total_item_count,
                }
            })
            .collect();
        Ok(folders)
    }

    async fn collect_folder_pages(
        &self,
        first_url: Url,
        out: &mut Vec<RawFolder>,
        seen: &mut HashSet<String>,
        queue: &mut VecDeque<String>,
        pages: &mut usize,
    ) -> Result<(), GraphError> {
        let mut next = Some(first_url);
        while let Some(url) = next {
            if *pages >= MAX_FOLDER_PAGES || out.len() >= MAX_FOLDERS {
                break;
            }
            *pages += 1;
            let page: FolderListPage = self.get_json(&url).await?;
            for folder in page.value {
                if out.len() >= MAX_FOLDERS {
                    break;
                }
                if seen.insert(folder.id.clone()) {
                    if folder.child_folder_count > 0 {
                        queue.push_back(folder.id.clone());
                    }
                    out.push(folder);
                }
            }
            next = match page.next_link {
                Some(raw_next) => {
                    let parsed = Url::parse(&raw_next).map_err(|_| GraphError::Protocol)?;
                    self.verify_origin(&parsed)?;
                    Some(parsed)
                }
                None => None,
            };
        }
        Ok(())
    }

    async fn resolve_well_known_roles(&self) -> Result<HashMap<String, FolderRole>, GraphError> {
        let requests: Vec<_> = WELL_KNOWN_FOLDERS
            .iter()
            .map(|(name, _)| {
                json!({
                    "id": name,
                    "method": "GET",
                    "url": format!("/me/mailFolders/{name}?$select=id")
                })
            })
            .collect();
        let batch_url = self.endpoint("/$batch")?;
        match self
            .post_json::<BatchResponse>(&batch_url, &json!({ "requests": requests }))
            .await
        {
            Ok(batch) => {
                let mut roles = HashMap::new();
                for sub in batch.responses {
                    match sub.status {
                        200 => {
                            if let Some(folder_id) = sub
                                .body
                                .as_ref()
                                .and_then(|b| b.get("id"))
                                .and_then(|v| v.as_str())
                                && let Some((_, role)) =
                                    WELL_KNOWN_FOLDERS.iter().find(|(name, _)| *name == sub.id)
                            {
                                roles.insert(folder_id.to_owned(), *role);
                            }
                        }
                        404 => continue,
                        other => return Err(classify_status(other, None, false)),
                    }
                }
                Ok(roles)
            }
            // Fallback for minimal endpoints/mocks that do not implement `/$batch`.
            Err(GraphError::NotFound | GraphError::BadRequest | GraphError::Server(501)) => {
                let mut roles = HashMap::new();
                for (name, role) in WELL_KNOWN_FOLDERS {
                    let url = self.endpoint(&format!("/me/mailFolders/{name}?$select=id"))?;
                    match self.get_json::<BatchFolderBody>(&url).await {
                        Ok(body) => {
                            if let Some(id) = body.id {
                                roles.insert(id, role);
                            }
                        }
                        Err(GraphError::NotFound) => continue,
                        Err(error) => return Err(error),
                    }
                }
                Ok(roles)
            }
            Err(error) => Err(error),
        }
    }

    /// Creates a new mail folder at root (`POST /me/mailFolders`) or nested
    /// under `parent_id` (`POST /me/mailFolders/{parent_id}/childFolders`).
    pub(crate) async fn create_folder(
        &self,
        parent_id: Option<&str>,
        display_name: &str,
    ) -> Result<String, GraphError> {
        let suffix = match parent_id {
            Some(pid) => format!("/me/mailFolders/{}/childFolders", encode_path_segment(pid)),
            None => "/me/mailFolders".to_owned(),
        };
        let url = self.endpoint(&suffix)?;
        let parsed: BatchFolderBody = self
            .post_json(&url, &json!({ "displayName": display_name }))
            .await?;
        parsed
            .id
            .filter(|id| !id.trim().is_empty())
            .ok_or(GraphError::Protocol)
    }

    /// Renames a user folder in place (`PATCH /me/mailFolders/{id}`).
    pub(crate) async fn rename_folder(
        &self,
        folder_id: &str,
        display_name: &str,
    ) -> Result<(), GraphError> {
        let encoded = encode_path_segment(folder_id);
        let url = self.endpoint(&format!("/me/mailFolders/{encoded}"))?;
        let bytes = serde_json::to_vec(&json!({ "displayName": display_name }))
            .map_err(|_| GraphError::Protocol)?;
        let reply = self
            .request(
                Method::PATCH,
                &url,
                &[],
                Some(bytes),
                DEFAULT_TIMEOUT,
                256 * 1024,
            )
            .await?;
        check_status(&reply, false)
    }

    /// Permanently removes a folder and its descendants (`DELETE /me/mailFolders/{id}`).
    pub(crate) async fn delete_folder_permanent(&self, folder_id: &str) -> Result<(), GraphError> {
        let encoded = encode_path_segment(folder_id);
        let url = self.endpoint(&format!("/me/mailFolders/{encoded}"))?;
        let reply = self
            .request(Method::DELETE, &url, &[], None, DEFAULT_TIMEOUT, 64 * 1024)
            .await?;
        check_status(&reply, false)
    }

    /// Discovers the live server subtree rooted at `root_folder_id`, rescues
    /// every message in every discovered folder deepest-first into
    /// `trash_folder_id`, and deletes each folder deepest-first so unsynced
    /// server child folders are never lost to cascading folder deletion.
    pub(crate) async fn delete_folder_tree_to_trash(
        &self,
        root_folder_id: &str,
        trash_folder_id: &str,
    ) -> Result<u32, GraphError> {
        if root_folder_id == trash_folder_id {
            return Err(GraphError::FolderRejected);
        }
        let mut discovered: Vec<String> = vec![root_folder_id.to_owned()];
        let mut seen: HashSet<String> = HashSet::from([root_folder_id.to_owned()]);
        let mut queue: VecDeque<String> = VecDeque::from([root_folder_id.to_owned()]);
        let mut pages = 0usize;

        while let Some(parent_id) = queue.pop_front() {
            let encoded = encode_path_segment(&parent_id);
            let mut next = Some(self.endpoint(&format!(
                "/me/mailFolders/{encoded}/childFolders?$select={FOLDER_SELECT}&$top=100"
            ))?);
            while let Some(url) = next {
                if pages >= MAX_FOLDER_PAGES {
                    return Err(GraphError::TooLarge);
                }
                pages += 1;
                let page: FolderListPage = match self.get_json(&url).await {
                    Ok(page) => page,
                    Err(GraphError::NotFound) if parent_id != root_folder_id => break,
                    Err(error) => return Err(error),
                };
                for child in page.value {
                    if child.id == trash_folder_id {
                        return Err(GraphError::FolderRejected);
                    }
                    if seen.insert(child.id.clone()) {
                        if discovered.len() >= MAX_FOLDERS {
                            return Err(GraphError::TooLarge);
                        }
                        if child.child_folder_count > 0 {
                            queue.push_back(child.id.clone());
                        }
                        discovered.push(child.id);
                    }
                }
                next = match page.next_link {
                    Some(raw_next) => {
                        let parsed = Url::parse(&raw_next).map_err(|_| GraphError::Protocol)?;
                        self.verify_origin(&parsed)?;
                        Some(parsed)
                    }
                    None => None,
                };
            }
        }

        let mut total_moved = 0u32;
        for folder_id in discovered.iter().rev() {
            match self
                .rescue_folder_messages_to_trash(folder_id, trash_folder_id)
                .await
            {
                Ok(moved) => total_moved = total_moved.saturating_add(moved),
                Err(GraphError::NotFound) if folder_id != root_folder_id => continue,
                Err(error) => return Err(error),
            }
            match self.delete_folder_permanent(folder_id).await {
                Ok(()) => {}
                Err(GraphError::NotFound) if folder_id != root_folder_id => {}
                Err(error) => return Err(error),
            }
        }
        Ok(total_moved)
    }

    /// Moves every message currently in `folder_id` into `trash_folder_id`
    /// using chunked `/$batch` moves (falling back to individual moves when
    /// `/$batch` is unavailable).
    pub(crate) async fn rescue_folder_messages_to_trash(
        &self,
        folder_id: &str,
        trash_folder_id: &str,
    ) -> Result<u32, GraphError> {
        let encoded = encode_path_segment(folder_id);
        let url = self.endpoint(&format!(
            "/me/mailFolders/{encoded}/messages?$select=id&$top=100"
        ))?;
        let mut total_moved = 0u32;
        let mut previous_ids: HashSet<String> = HashSet::new();
        for _ in 0..MAX_MESSAGE_OP_ROUNDS {
            let page: MessageIdPage = self.get_json(&url).await?;
            let ids: Vec<String> = page
                .value
                .into_iter()
                .filter_map(|row| row.id.filter(|id| !id.trim().is_empty()))
                .collect();
            if ids.is_empty() {
                return Ok(total_moved);
            }
            if ids.iter().all(|id| previous_ids.contains(id)) {
                return Err(GraphError::Protocol);
            }
            previous_ids = ids.iter().cloned().collect();
            for chunk in ids.chunks(GRAPH_BATCH_LIMIT) {
                total_moved = total_moved
                    .saturating_add(self.batch_move_messages(chunk, trash_folder_id).await?);
            }
        }
        Err(GraphError::TooLarge)
    }

    /// Permanently deletes all messages inside a Trash or Junk folder via
    /// chunked `/$batch` `DELETE /me/messages/{id}` calls (with sequential
    /// fallback when `/$batch` is unavailable).
    pub(crate) async fn empty_folder(&self, folder_id: &str) -> Result<u32, GraphError> {
        let encoded = encode_path_segment(folder_id);
        let url = self.endpoint(&format!(
            "/me/mailFolders/{encoded}/messages?$select=id&$top=100"
        ))?;
        let mut total_deleted = 0u32;
        let mut previous_ids: HashSet<String> = HashSet::new();
        for _ in 0..MAX_MESSAGE_OP_ROUNDS {
            let page: MessageIdPage = self.get_json(&url).await?;
            let ids: Vec<String> = page
                .value
                .into_iter()
                .filter_map(|row| row.id.filter(|id| !id.trim().is_empty()))
                .collect();
            if ids.is_empty() {
                return Ok(total_deleted);
            }
            if ids.iter().all(|id| previous_ids.contains(id)) {
                return Err(GraphError::Protocol);
            }
            previous_ids = ids.iter().cloned().collect();
            for chunk in ids.chunks(GRAPH_BATCH_LIMIT) {
                total_deleted =
                    total_deleted.saturating_add(self.batch_delete_messages(chunk).await?);
            }
        }
        Err(GraphError::TooLarge)
    }

    async fn batch_move_messages(
        &self,
        item_ids: &[String],
        destination_folder_id: &str,
    ) -> Result<u32, GraphError> {
        let batch_url = self.endpoint("/$batch")?;
        let mut pending: Vec<(String, String)> = item_ids
            .iter()
            .enumerate()
            .map(|(idx, id)| (idx.to_string(), id.clone()))
            .collect();
        let mut moved = 0u32;
        for attempt in 0..=2usize {
            let requests: Vec<_> = pending
                .iter()
                .map(|(req_id, item_id)| {
                    json!({
                        "id": req_id,
                        "method": "POST",
                        "url": format!("/me/messages/{}/move", encode_path_segment(item_id)),
                        "headers": { "Content-Type": "application/json" },
                        "body": { "destinationId": destination_folder_id }
                    })
                })
                .collect();
            match self
                .post_json::<BatchResponse>(&batch_url, &json!({ "requests": requests }))
                .await
            {
                Ok(batch) => {
                    let mut retry_ids = Vec::new();
                    let mut retry_delay = Duration::from_millis(20);
                    let id_by_req: HashMap<&str, &str> = pending
                        .iter()
                        .map(|(req_id, item_id)| (req_id.as_str(), item_id.as_str()))
                        .collect();
                    let mut seen_responses = HashSet::new();
                    for sub in batch.responses {
                        let Some(&item_id) = id_by_req.get(sub.id.as_str()) else {
                            return Err(GraphError::Protocol);
                        };
                        if !seen_responses.insert(sub.id.clone()) {
                            return Err(GraphError::Protocol);
                        }
                        match sub.status {
                            200..=299 => moved = moved.saturating_add(1),
                            404 => {}
                            429 | 503 if attempt < 2 => {
                                retry_ids.push((sub.id.clone(), item_id.to_owned()));
                                retry_delay = retry_delay.max(batch_retry_delay(&sub, attempt));
                            }
                            other => {
                                let code = batch_error_code(&sub);
                                return Err(classify_status(other, code, false));
                            }
                        }
                    }
                    if seen_responses.len() < pending.len() {
                        return Err(GraphError::Protocol);
                    }
                    if retry_ids.is_empty() {
                        return Ok(moved);
                    }
                    pending = retry_ids;
                    tokio::time::sleep(retry_delay).await;
                }
                Err(GraphError::RateLimited | GraphError::Server(503)) if attempt < 2 => {
                    tokio::time::sleep(outer_batch_retry_delay(attempt)).await;
                }
                Err(GraphError::NotFound | GraphError::BadRequest | GraphError::Server(501)) => {
                    for (_, item_id) in pending {
                        match self.move_message(&item_id, destination_folder_id).await {
                            Ok(_) => moved = moved.saturating_add(1),
                            Err(GraphError::NotFound) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    return Ok(moved);
                }
                Err(error) => return Err(error),
            }
        }
        Err(GraphError::RateLimited)
    }

    async fn batch_delete_messages(&self, item_ids: &[String]) -> Result<u32, GraphError> {
        let batch_url = self.endpoint("/$batch")?;
        let mut pending: Vec<(String, String)> = item_ids
            .iter()
            .enumerate()
            .map(|(idx, id)| (idx.to_string(), id.clone()))
            .collect();
        let mut deleted = 0u32;
        for attempt in 0..=2usize {
            let requests: Vec<_> = pending
                .iter()
                .map(|(req_id, item_id)| {
                    json!({
                        "id": req_id,
                        "method": "DELETE",
                        "url": format!("/me/messages/{}", encode_path_segment(item_id)),
                    })
                })
                .collect();
            match self
                .post_json::<BatchResponse>(&batch_url, &json!({ "requests": requests }))
                .await
            {
                Ok(batch) => {
                    let mut retry_ids = Vec::new();
                    let mut retry_delay = Duration::from_millis(20);
                    let id_by_req: HashMap<&str, &str> = pending
                        .iter()
                        .map(|(req_id, item_id)| (req_id.as_str(), item_id.as_str()))
                        .collect();
                    let mut seen_responses = HashSet::new();
                    for sub in batch.responses {
                        let Some(&item_id) = id_by_req.get(sub.id.as_str()) else {
                            return Err(GraphError::Protocol);
                        };
                        if !seen_responses.insert(sub.id.clone()) {
                            return Err(GraphError::Protocol);
                        }
                        match sub.status {
                            200..=299 => deleted = deleted.saturating_add(1),
                            404 => {}
                            429 | 503 if attempt < 2 => {
                                retry_ids.push((sub.id.clone(), item_id.to_owned()));
                                retry_delay = retry_delay.max(batch_retry_delay(&sub, attempt));
                            }
                            other => {
                                let code = batch_error_code(&sub);
                                return Err(classify_status(other, code, false));
                            }
                        }
                    }
                    if seen_responses.len() < pending.len() {
                        return Err(GraphError::Protocol);
                    }
                    if retry_ids.is_empty() {
                        return Ok(deleted);
                    }
                    pending = retry_ids;
                    tokio::time::sleep(retry_delay).await;
                }
                Err(GraphError::RateLimited | GraphError::Server(503)) if attempt < 2 => {
                    tokio::time::sleep(outer_batch_retry_delay(attempt)).await;
                }
                Err(GraphError::NotFound | GraphError::BadRequest | GraphError::Server(501)) => {
                    for (_, item_id) in pending {
                        match self.delete_message(&item_id).await {
                            Ok(()) => deleted = deleted.saturating_add(1),
                            Err(GraphError::NotFound) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    return Ok(deleted);
                }
                Err(error) => return Err(error),
            }
        }
        Err(GraphError::RateLimited)
    }
}

fn batch_error_code(sub: &BatchSubResponse) -> Option<&str> {
    sub.body
        .as_ref()
        .and_then(|body| body.get("error"))
        .and_then(|error| error.get("code"))
        .and_then(|code| code.as_str())
}

fn outer_batch_retry_delay(attempt: usize) -> Duration {
    #[cfg(test)]
    {
        let _ = attempt;
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    {
        Duration::from_millis(200 * (1u64 << attempt.min(3)))
    }
}

fn batch_retry_delay(sub: &BatchSubResponse, attempt: usize) -> Duration {
    if let Some(secs) = sub
        .headers
        .as_ref()
        .and_then(|headers| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
                .map(|(_, v)| v)
        })
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs.min(5));
    }
    #[cfg(test)]
    {
        let _ = attempt;
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs((attempt as u64 + 1).min(5))
    }
}
