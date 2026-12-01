//! Read-only MailHub instance protocol. The only route to the service is
//! the account's verified HTTPS origin, through the supplied account route.
use std::time::Duration;

use chrono::{DateTime, Utc};
use hyper::{Method, header};
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

use crate::{
    mail::render::MAX_MESSAGE_BYTES,
    net::{
        NetRoute,
        http::{self, HttpError, HttpRequest},
    },
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    InvalidOrigin,
    InvalidToken,
    Network,
    Proxy,
    Timeout,
    TooLarge,
    Unauthorized,
    NotFound,
    CursorRejected,
    Protocol,
    Unavailable(Option<Duration>),
}

pub(crate) fn origin(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value.trim()).map_err(|_| Error::InvalidOrigin)?;
    if url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::InvalidOrigin);
    }
    Ok(url)
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Identity {
    api_version: u32,
    pub instance_id: String,
    pub mail_epoch: String,
    pub name: String,
    capabilities: Capabilities,
}

#[derive(Clone, Deserialize)]
struct Capabilities {
    read: bool,
}

#[derive(Deserialize)]
pub(crate) struct DirectoryPage {
    pub items: Vec<Address>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize, serde::Serialize)]
pub(crate) struct Address {
    pub email: String,
    pub projects: Vec<Project>,
}

#[derive(Deserialize, serde::Serialize)]
pub(crate) struct Project {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Message {
    pub id: String,
    pub received_at: DateTime<Utc>,
    pub from_email: String,
    pub to_email: String,
    pub subject: String,
    pub raw_size: u32,
    pub message_id: Option<String>,
    pub project: Option<Project>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub items: Vec<Message>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub delta_cursor: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Mode<'a> {
    Bootstrap,
    History(&'a str),
    Delta(&'a str),
}

pub(crate) struct Client<'a> {
    origin: Url,
    authorization: header::HeaderValue,
    route: &'a NetRoute,
    #[cfg(test)]
    pub test_tls: Option<std::sync::Arc<rustls::ClientConfig>>,
}

impl<'a> Client<'a> {
    pub(crate) fn new(service: &str, bearer: &str, route: &'a NetRoute) -> Result<Self, Error> {
        if bearer.is_empty() || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::InvalidToken);
        }
        Ok(Self {
            origin: origin(service)?,
            route,
            #[cfg(test)]
            test_tls: None,
            authorization: http::sensitive_header(&format!("Bearer {bearer}"))
                .ok_or(Error::InvalidToken)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_test_tls(
        mut self,
        config: Option<std::sync::Arc<rustls::ClientConfig>>,
    ) -> Self {
        self.test_tls = config;
        self
    }

    fn endpoint(&self, path: &str) -> Url {
        let mut url = self.origin.clone();
        url.set_path("/v1/mailbox-client/");
        url.path_segments_mut()
            .expect("HTTPS origin")
            .pop_if_empty()
            .push(path);
        url
    }

    pub(crate) async fn connection(&self) -> Result<Identity, Error> {
        let identity: Identity = self.json(self.endpoint("connection")).await?;
        if identity.api_version != 1
            || !identity.capabilities.read
            || identity.instance_id.is_empty()
            || identity.mail_epoch.is_empty()
            || identity.name.trim().is_empty()
        {
            return Err(Error::Protocol);
        }
        Ok(identity)
    }

    pub(crate) async fn directory(&self, cursor: Option<&str>) -> Result<DirectoryPage, Error> {
        let mut url = self.endpoint("directory");
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        let page: DirectoryPage = self.json(url).await?;
        if page.items.iter().any(|address| {
            address.email.is_empty() || address.projects.iter().any(|p| p.id.is_empty())
        }) || page
            .next_cursor
            .as_deref()
            .is_some_and(|next| next.is_empty() || Some(next) == cursor)
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }

    pub(crate) async fn messages(&self, mode: Mode<'_>) -> Result<Page, Error> {
        let (name, cursor) = match mode {
            Mode::Bootstrap => ("bootstrap", None),
            Mode::History(cursor) => ("history", Some(cursor)),
            Mode::Delta(cursor) => ("delta", Some(cursor)),
        };
        let mut url = self.endpoint("messages");
        url.query_pairs_mut().append_pair("mode", name);
        if let Some(cursor) = cursor {
            url.query_pairs_mut().append_pair("cursor", cursor);
        }
        let page: Page = self.json(url).await?;
        let next = page.next_cursor.as_deref();
        let valid = match mode {
            Mode::Bootstrap => {
                page.delta_cursor.as_deref().is_some_and(|c| !c.is_empty())
                    && page.has_more == next.is_some()
            }
            Mode::History(previous) => page.has_more == next.is_some() && next != Some(previous),
            Mode::Delta(previous) if page.items.is_empty() => {
                !page.has_more && next == Some(previous)
            }
            Mode::Delta(previous) => next.is_some() && next != Some(previous),
        };
        if !valid
            || next == Some("")
            || page.items.len() > 100
            || page.items.iter().any(|item| {
                item.id.is_empty()
                    || item.id == "."
                    || item.id == ".."
                    || item.to_email.is_empty()
                    || item
                        .project
                        .as_ref()
                        .is_some_and(|project| project.id.is_empty())
            })
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }

    pub(crate) async fn raw(&self, id: &str) -> Result<Vec<u8>, Error> {
        if id.is_empty() || id == "." || id == ".." {
            return Err(Error::Protocol);
        }
        let mut url = self.endpoint("messages");
        url.path_segments_mut()
            .expect("HTTPS origin")
            .push(id)
            .push("raw");
        self.get(url, "message/rfc822", MAX_MESSAGE_BYTES).await
    }

    async fn json<T: DeserializeOwned>(&self, url: Url) -> Result<T, Error> {
        let bytes = self.get(url, "application/json", 4 * 1024 * 1024).await?;
        serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)
    }

    async fn get(
        &self,
        url: Url,
        media_type: &'static str,
        limit: usize,
    ) -> Result<Vec<u8>, Error> {
        let request = HttpRequest {
            method: Method::GET,
            url: &url,
            route: self.route,
            headers: vec![
                (header::AUTHORIZATION, self.authorization.clone()),
                (header::ACCEPT, header::HeaderValue::from_static(media_type)),
            ],
            body: None,
            timeout: Duration::from_secs(45),
            max_response_bytes: limit,
        };
        #[cfg(test)]
        let response = match &self.test_tls {
            Some(config) => http::send_with_test_tls(request, config.clone()).await,
            None => http::send(request).await,
        };
        #[cfg(not(test))]
        let response = http::send(request).await;
        let reply = response.map_err(|e| match e {
            HttpError::Network => Error::Network,
            HttpError::Proxy => Error::Proxy,
            HttpError::Timeout => Error::Timeout,
            HttpError::TooLarge => Error::TooLarge,
            HttpError::Invalid => Error::Protocol,
        })?;
        match reply.status {
            200 if reply
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| {
                    v.split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .eq_ignore_ascii_case(media_type)
                }) =>
            {
                Ok(reply.body)
            }
            401 | 403 => Err(Error::Unauthorized),
            404 | 410 if media_type == "message/rfc822" => Err(Error::NotFound),
            409 | 410 => Err(Error::CursorRejected),
            429 | 500..=599 => Err(Error::Unavailable(
                reply
                    .headers
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(retry_after),
            )),
            _ => Err(Error::Protocol),
        }
    }
}

fn retry_after(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.trim().parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        (date.with_timezone(&Utc) - Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}
