use std::collections::{HashMap, HashSet, VecDeque};

use serde::Deserialize;
use serde_json::json;
use url::Url;

use super::http::{GraphClient, GraphError, classify_status, encode_path_segment};
use crate::mail::FolderRole;

const FOLDER_SELECT: &str =
    "id,displayName,parentFolderId,childFolderCount,unreadItemCount,totalItemCount";
const MAX_FOLDER_PAGES: usize = 200;
const MAX_FOLDERS: usize = 1_000;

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
    body: Option<BatchFolderBody>,
}

#[derive(Deserialize)]
struct BatchFolderBody {
    id: Option<String>,
}

impl GraphClient {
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
                            if let Some(folder_id) = sub.body.and_then(|b| b.id)
                                && let Some((_, role)) =
                                    WELL_KNOWN_FOLDERS.iter().find(|(name, _)| *name == sub.id)
                            {
                                roles.insert(folder_id, *role);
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
}
