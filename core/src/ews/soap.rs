//! Bounded, namespace-aware EWS SOAP construction and parsing. DTD/entity
//! declarations are disabled in roxmltree; element names alone never confer trust.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use roxmltree::{Document, Node, ParsingOptions};

use super::{EwsError, EwsFolder, EwsItem, EwsItemFilter, EwsPage};
use crate::mail::MailAddress;
use crate::smtp::message::SmtpEnvelope;

pub(super) const MESSAGES: &str = "http://schemas.microsoft.com/exchange/services/2006/messages";
pub(super) const TYPES: &str = "http://schemas.microsoft.com/exchange/services/2006/types";
const SOAP: &str = "http://schemas.xmlsoap.org/soap/envelope/";

pub(super) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn envelope(body: String) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"{SOAP}\" xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><s:Header><t:RequestServerVersion Version=\"Exchange2013_SP1\"/></s:Header><s:Body>{body}</s:Body></s:Envelope>"
    )
}

pub(super) fn probe() -> String {
    distinguished(&["inbox"])
}

/// One `GetFolder` for several well-known folders; the server answers with
/// one response message per id, in request order.
pub(super) fn distinguished(names: &[&str]) -> String {
    envelope(format!(
        "<m:GetFolder><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape></m:FolderShape><m:FolderIds>{}</m:FolderIds></m:GetFolder>",
        names
            .iter()
            .map(|name| format!("<t:DistinguishedFolderId Id=\"{}\"/>", escape(name)))
            .collect::<String>()
    ))
}

/// Keep optional MAPI fields out of the normal directory and five-role requests.
pub(super) fn archive_properties(candidates: &[&str]) -> String {
    let ids = candidates
        .iter()
        .map(|id| format!(r#"<t:FolderId Id="{}"/>"#, escape(id)))
        .collect::<String>();
    envelope(format!(
        concat!(
            "<m:GetFolder><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>",
            r#"<t:ExtendedFieldURI PropertyTag="0x35FF" PropertyType="Binary"/>"#,
            r#"<t:ExtendedFieldURI PropertyTag="0x0FFF" PropertyType="Binary"/>"#,
            "</t:AdditionalProperties></m:FolderShape><m:FolderIds>",
            r#"<t:DistinguishedFolderId Id="inbox"/><t:DistinguishedFolderId Id="msgfolderroot"/>"#,
            "{}</m:FolderIds></m:GetFolder>"
        ),
        ids
    ))
}

pub(super) fn folder_counts(ids: &[&str]) -> String {
    let folders = ids
        .iter()
        .map(|id| format!(r#"<t:FolderId Id="{}"/>"#, escape(id)))
        .collect::<String>();
    envelope(format!(
        "<m:GetFolder><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>{}</t:AdditionalProperties></m:FolderShape><m:FolderIds>{folders}</m:FolderIds></m:GetFolder>",
        fields(&["folder:TotalCount", "folder:UnreadCount"])
    ))
}

pub(super) fn folders(offset: usize) -> String {
    envelope(format!(
        "<m:FindFolder Traversal=\"Deep\"><m:FolderShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>{}</t:AdditionalProperties></m:FolderShape><m:IndexedPageFolderView MaxEntriesReturned=\"256\" Offset=\"{offset}\" BasePoint=\"Beginning\"/><m:ParentFolderIds><t:DistinguishedFolderId Id=\"msgfolderroot\"/></m:ParentFolderIds></m:FindFolder>",
        fields(&[
            "folder:DisplayName",
            "folder:ParentFolderId",
            "folder:FolderClass",
            "folder:TotalCount",
            "folder:UnreadCount"
        ])
    ))
}

fn fields(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("<t:FieldURI FieldURI=\"{name}\"/>"))
        .collect()
}

pub(super) fn items_range(
    id: &str,
    since: Option<DateTime<Utc>>,
    before: Option<DateTime<Utc>>,
    offset: usize,
    limit: usize,
) -> String {
    let restriction = match (since, before) {
        (Some(since), Some(before)) => format!(
            concat!(
                "<m:Restriction><t:And>",
                "<t:IsGreaterThanOrEqualTo><t:FieldURI FieldURI=\"item:DateTimeReceived\"/>",
                "<t:FieldURIOrConstant><t:Constant Value=\"{since}\"/></t:FieldURIOrConstant></t:IsGreaterThanOrEqualTo>",
                "<t:IsLessThanOrEqualTo><t:FieldURI FieldURI=\"item:DateTimeReceived\"/>",
                "<t:FieldURIOrConstant><t:Constant Value=\"{before}\"/></t:FieldURIOrConstant></t:IsLessThanOrEqualTo>",
                "</t:And></m:Restriction>"
            ),
            since = since.to_rfc3339(),
            before = before.to_rfc3339(),
        ),
        (Some(since), None) => format!(
            concat!(
                "<m:Restriction><t:IsGreaterThanOrEqualTo><t:FieldURI FieldURI=\"item:DateTimeReceived\"/>",
                "<t:FieldURIOrConstant><t:Constant Value=\"{since}\"/></t:FieldURIOrConstant></t:IsGreaterThanOrEqualTo></m:Restriction>"
            ),
            since = since.to_rfc3339(),
        ),
        (None, Some(before)) => format!(
            concat!(
                "<m:Restriction><t:IsLessThanOrEqualTo><t:FieldURI FieldURI=\"item:DateTimeReceived\"/>",
                "<t:FieldURIOrConstant><t:Constant Value=\"{before}\"/></t:FieldURIOrConstant></t:IsLessThanOrEqualTo></m:Restriction>"
            ),
            before = before.to_rfc3339(),
        ),
        (None, None) => String::new(),
    };
    find_items_envelope(id, &restriction, offset, limit)
}

pub(super) fn items_filtered(
    id: &str,
    filter: EwsItemFilter,
    offset: usize,
    limit: usize,
) -> String {
    let restriction = match filter {
        EwsItemFilter::Unread => concat!(
            "<m:Restriction><t:IsEqualTo>",
            "<t:FieldURI FieldURI=\"message:IsRead\"/>",
            "<t:FieldURIOrConstant><t:Constant Value=\"false\"/></t:FieldURIOrConstant>",
            "</t:IsEqualTo></m:Restriction>"
        ),
        // Match both PidTagFlagStatus=2 (Flagged) and 1 (Complete) to stay
        // consistent with `parse_items`, which treats both as `is_flagged`.
        EwsItemFilter::Flagged => concat!(
            "<m:Restriction><t:Or>",
            "<t:IsEqualTo>",
            "<t:ExtendedFieldURI PropertyTag=\"0x1090\" PropertyType=\"Integer\"/>",
            "<t:FieldURIOrConstant><t:Constant Value=\"2\"/></t:FieldURIOrConstant>",
            "</t:IsEqualTo>",
            "<t:IsEqualTo>",
            "<t:ExtendedFieldURI PropertyTag=\"0x1090\" PropertyType=\"Integer\"/>",
            "<t:FieldURIOrConstant><t:Constant Value=\"1\"/></t:FieldURIOrConstant>",
            "</t:IsEqualTo>",
            "</t:Or></m:Restriction>"
        ),
    };
    find_items_envelope(id, restriction, offset, limit)
}

fn find_items_envelope(id: &str, restriction: &str, offset: usize, limit: usize) -> String {
    envelope(format!(
        concat!(
            "<m:FindItem Traversal=\"Shallow\"><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape>",
            "<t:AdditionalProperties>{properties}",
            "<t:ExtendedFieldURI PropertyTag=\"0x1080\" PropertyType=\"Integer\"/>",
            "<t:ExtendedFieldURI PropertyTag=\"0x1081\" PropertyType=\"Integer\"/>",
            "</t:AdditionalProperties></m:ItemShape>",
            "<m:IndexedPageItemView MaxEntriesReturned=\"{limit}\" Offset=\"{offset}\" BasePoint=\"Beginning\"/>",
            "{restriction}",
            "<m:SortOrder><t:FieldOrder Order=\"Descending\"><t:FieldURI FieldURI=\"item:DateTimeReceived\"/></t:FieldOrder></m:SortOrder>",
            "<m:ParentFolderIds><t:FolderId Id=\"{id}\"/></m:ParentFolderIds></m:FindItem>"
        ),
        properties = fields(&[
            "item:Subject",
            "item:DateTimeReceived",
            "item:DateTimeSent",
            "item:Size",
            "item:HasAttachments",
            "item:Flag",
            "item:InReplyTo",
            "message:IsRead",
            "message:InternetMessageId",
            "message:From",
            "message:References"
        ]),
        restriction = restriction,
        id = escape(id),
        limit = limit,
        offset = offset
    ))
}

fn item_id(id: &str, key: Option<&str>) -> String {
    let key = key
        .map(|key| format!(" ChangeKey=\"{}\"", escape(key)))
        .unwrap_or_default();
    format!("<t:ItemId Id=\"{}\"{key}/>", escape(id))
}

pub(super) fn get_mime(id: &str, _key: Option<&str>) -> String {
    envelope(format!(
        "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:IncludeMimeContent>true</t:IncludeMimeContent></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
        item_id(id, None)
    ))
}

/// One `GetItem` for the text bodies of several items.
pub(super) fn get_previews(items: &[(&str, Option<&str>)]) -> String {
    envelope(format!(
        "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:BodyType>Text</t:BodyType><t:AdditionalProperties><t:FieldURI FieldURI=\"item:Body\"/></t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
        items
            .iter()
            .map(|(id, key)| item_id(id, *key))
            .collect::<String>()
    ))
}

pub(super) fn get_parent(id: &str) -> String {
    envelope(format!(
        "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>{}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
        fields(&["item:ParentFolderId"]),
        item_id(id, None)
    ))
}

pub(super) fn parse_parent(
    bytes: &[u8],
    expected: &str,
) -> Result<(String, Option<String>), EwsError> {
    let doc = document(bytes)?;
    let response = response(&doc, "GetItemResponseMessage")?;
    let items = child(response, MESSAGES, "Items").ok_or(EwsError::Protocol)?;
    let mut rows = items.children().filter(Node::is_element);
    let item = rows.next().ok_or(EwsError::Protocol)?;
    if rows.next().is_some()
        || item.tag_name().namespace() != Some(TYPES)
        || identifier(item, "ItemId")?.0 != expected
    {
        return Err(EwsError::Protocol);
    }
    for field in ["ItemId", "ParentFolderId"] {
        if item
            .children()
            .filter(|n| n.has_tag_name((TYPES, field)))
            .count()
            != 1
        {
            return Err(EwsError::Protocol);
        }
    }
    let parent = identifier(item, "ParentFolderId")?.0;
    if parent.trim().is_empty() {
        return Err(EwsError::Protocol);
    }
    Ok((parent, identifier(item, "ItemId")?.1))
}

pub(super) fn get_recipients(ids: &[&str]) -> String {
    envelope(format!(
        "<m:GetItem><m:ItemShape><t:BaseShape>IdOnly</t:BaseShape><t:AdditionalProperties>{}</t:AdditionalProperties></m:ItemShape><m:ItemIds>{}</m:ItemIds></m:GetItem>",
        fields(&[
            "message:ToRecipients",
            "message:CcRecipients",
            "message:ReplyTo"
        ]),
        ids.iter().map(|id| item_id(id, None)).collect::<String>()
    ))
}

pub(super) fn flags(id: &str, read: Option<bool>, flagged: Option<bool>) -> String {
    let mut updates = String::new();
    if let Some(read) = read {
        updates.push_str(&format!("<t:SetItemField><t:FieldURI FieldURI=\"message:IsRead\"/><t:Message><t:IsRead>{read}</t:IsRead></t:Message></t:SetItemField>"));
    }
    if let Some(flagged) = flagged {
        updates.push_str(&format!("<t:SetItemField><t:FieldURI FieldURI=\"item:Flag\"/><t:Message><t:Flag><t:FlagStatus>{}</t:FlagStatus></t:Flag></t:Message></t:SetItemField>", if flagged { "Flagged" } else { "NotFlagged" }));
    }
    envelope(format!(
        "<m:UpdateItem MessageDisposition=\"SaveOnly\" ConflictResolution=\"AlwaysOverwrite\"><m:ItemChanges><t:ItemChange>{}<t:Updates>{updates}</t:Updates></t:ItemChange></m:ItemChanges></m:UpdateItem>",
        item_id(id, None)
    ))
}

/// Sets MAPI `PidTagIconIndex` (`0x1080`) and `PidTagLastVerbExecuted` (`0x1081`)
/// to reflect replied (261 / 102) or forwarded (262 / 104) status in Exchange.
pub(super) fn response_flags(id: &str, answered: bool, forwarded: bool) -> String {
    let (icon_index, last_verb) = if answered {
        (261_i32, 102_i32)
    } else if forwarded {
        (262_i32, 104_i32)
    } else {
        return String::new();
    };
    let updates = format!(
        concat!(
            "<t:SetItemField><t:ExtendedFieldURI PropertyTag=\"0x1080\" PropertyType=\"Integer\"/>",
            "<t:Message><t:ExtendedProperty><t:ExtendedFieldURI PropertyTag=\"0x1080\" PropertyType=\"Integer\"/><t:Value>{icon_index}</t:Value></t:ExtendedProperty></t:Message></t:SetItemField>",
            "<t:SetItemField><t:ExtendedFieldURI PropertyTag=\"0x1081\" PropertyType=\"Integer\"/>",
            "<t:Message><t:ExtendedProperty><t:ExtendedFieldURI PropertyTag=\"0x1081\" PropertyType=\"Integer\"/><t:Value>{last_verb}</t:Value></t:ExtendedProperty></t:Message></t:SetItemField>"
        ),
        icon_index = icon_index,
        last_verb = last_verb,
    );
    envelope(format!(
        "<m:UpdateItem MessageDisposition=\"SaveOnly\" ConflictResolution=\"AlwaysOverwrite\"><m:ItemChanges><t:ItemChange>{}<t:Updates>{updates}</t:Updates></t:ItemChange></m:ItemChanges></m:UpdateItem>",
        item_id(id, None)
    ))
}

pub(super) fn delete(id: &str, _key: Option<&str>, permanent: bool) -> String {
    envelope(format!(
        "<m:DeleteItem DeleteType=\"{}\" SendMeetingCancellations=\"SendToNone\" AffectedTaskOccurrences=\"AllOccurrences\"><m:ItemIds>{}</m:ItemIds></m:DeleteItem>",
        if permanent {
            "HardDelete"
        } else {
            "MoveToDeletedItems"
        },
        item_id(id, None)
    ))
}

pub(super) fn create_folder(parent_id: Option<&str>, name: &str) -> String {
    let parent = match parent_id {
        Some(id) => format!("<t:FolderId Id=\"{}\"/>", escape(id)),
        None => "<t:DistinguishedFolderId Id=\"msgfolderroot\"/>".to_owned(),
    };
    envelope(format!(
        "<m:CreateFolder><m:ParentFolderId>{parent}</m:ParentFolderId><m:Folders><t:Folder><t:FolderClass>IPF.Note</t:FolderClass><t:DisplayName>{}</t:DisplayName></t:Folder></m:Folders></m:CreateFolder>",
        escape(name)
    ))
}

pub(super) fn rename_folder(folder_id: &str, name: &str) -> String {
    envelope(format!(
        "<m:UpdateFolder><m:FolderChanges><t:FolderChange><t:FolderId Id=\"{}\"/><t:Updates><t:SetFolderField><t:FieldURI FieldURI=\"folder:DisplayName\"/><t:Folder><t:DisplayName>{}</t:DisplayName></t:Folder></t:SetFolderField></t:Updates></t:FolderChange></m:FolderChanges></m:UpdateFolder>",
        escape(folder_id),
        escape(name)
    ))
}

pub(super) fn delete_folder(folder_id: &str, permanent: bool) -> String {
    envelope(format!(
        "<m:DeleteFolder DeleteType=\"{}\"><m:FolderIds><t:FolderId Id=\"{}\"/></m:FolderIds></m:DeleteFolder>",
        if permanent {
            "HardDelete"
        } else {
            "MoveToDeletedItems"
        },
        escape(folder_id)
    ))
}

pub(super) fn empty_folder(folder_id: &str) -> String {
    envelope(format!(
        "<m:EmptyFolder DeleteType=\"HardDelete\" DeleteSubFolders=\"false\"><m:FolderIds><t:FolderId Id=\"{}\"/></m:FolderIds></m:EmptyFolder>",
        escape(folder_id)
    ))
}

pub(super) fn move_item(item_id: &str, destination_folder_id: &str) -> String {
    envelope(format!(
        "<m:MoveItem><m:ToFolderId><t:FolderId Id=\"{}\"/></m:ToFolderId><m:ItemIds><t:ItemId Id=\"{}\"/></m:ItemIds></m:MoveItem>",
        escape(destination_folder_id),
        escape(item_id)
    ))
}

pub(super) fn parse_moved_item(bytes: &[u8]) -> Result<Option<(String, Option<String>)>, EwsError> {
    let doc = document(bytes)?;
    let response = response(&doc, "MoveItemResponseMessage")?;
    let Some(items) = child(response, MESSAGES, "Items") else {
        return Ok(None);
    };
    let mut rows = items.children().filter(Node::is_element);
    let Some(item) = rows.next() else {
        return Ok(None);
    };
    if rows.next().is_some() {
        return Err(EwsError::Protocol);
    }
    let mut ids = item
        .children()
        .filter(|node| node.has_tag_name((TYPES, "ItemId")));
    let Some(id) = ids.next() else {
        return Ok(None);
    };
    if ids.next().is_some() {
        return Err(EwsError::Protocol);
    }
    if id
        .attribute("Id")
        .is_none_or(|value| value.trim().is_empty())
    {
        return Ok(None);
    }
    Ok(Some(identifier(item, "ItemId")?))
}

pub(super) fn parse_created_folder(bytes: &[u8]) -> Result<String, EwsError> {
    let doc = document(bytes)?;
    let response = response(&doc, "CreateFolderResponseMessage")?;
    let folders = child(response, MESSAGES, "Folders").ok_or(EwsError::Protocol)?;
    let mut rows = folders.children().filter(Node::is_element);
    let folder = rows.next().ok_or(EwsError::Protocol)?;
    if rows.next().is_some() || !folder.has_tag_name((TYPES, "Folder")) {
        return Err(EwsError::Protocol);
    }
    let (id, _) = identifier(folder, "FolderId")?;
    Ok(id)
}

pub(super) fn send(
    mime: &[u8],
    envelope_to: &SmtpEnvelope,
    saved_folder: Option<&str>,
) -> Result<String, EwsError> {
    if mime.is_empty() || mime.len() > 32 * 1024 * 1024 || envelope_to.recipients.is_empty() {
        return Err(EwsError::TooLarge);
    }
    let parsed = mail_parser::MessageParser::default()
        .parse(mime)
        .ok_or(EwsError::Protocol)?;
    // The frozen envelope is authoritative; headers determine visible roles,
    // never who receives a message. Bcc is deliberately absent from MIME.
    if parsed.bcc().is_some() {
        return Err(EwsError::Protocol);
    }
    let visible = |addresses: Option<&mail_parser::Address<'_>>| -> Vec<String> {
        addresses
            .into_iter()
            .flat_map(|value| value.iter())
            .filter_map(|value| value.address())
            .map(str::to_owned)
            .collect()
    };
    let to = visible(parsed.to());
    let cc = visible(parsed.cc());
    let mut unique = std::collections::HashSet::new();
    let mut to_final = Vec::new();
    let mut cc_final = Vec::new();
    let mut bcc_final = Vec::new();
    for address in &envelope_to.recipients {
        if !crate::drafts::validate::valid_address(address) {
            return Err(EwsError::Protocol);
        }
        if !unique.insert(address.to_ascii_lowercase()) {
            continue;
        }
        if to.iter().any(|value| value.eq_ignore_ascii_case(address)) {
            to_final.push(address.as_str());
        } else if cc.iter().any(|value| value.eq_ignore_ascii_case(address)) {
            cc_final.push(address.as_str());
        } else {
            bcc_final.push(address.as_str());
        }
    }
    if !crate::drafts::validate::valid_address(&envelope_to.from) {
        return Err(EwsError::Protocol);
    }
    let recipients = |name: &str, addresses: &[&str]| {
        format!(
            "<t:{name}>{}</t:{name}>",
            addresses
                .iter()
                .map(|address| format!(
                    "<t:Mailbox><t:EmailAddress>{}</t:EmailAddress></t:Mailbox>",
                    escape(address)
                ))
                .collect::<String>()
        )
    };
    Ok(envelope(format!(
        concat!(
            "<m:CreateItem MessageDisposition=\"SendAndSaveCopy\"><m:SavedItemFolderId>{folder}</m:SavedItemFolderId>",
            "<m:Items><t:Message><t:MimeContent>{mime}</t:MimeContent>",
            "{to}{cc}{bcc}<t:From><t:Mailbox><t:EmailAddress>{from}</t:EmailAddress></t:Mailbox></t:From>",
            "</t:Message></m:Items></m:CreateItem>"
        ),
        mime = STANDARD.encode(mime),
        folder = match saved_folder {
            Some(id) => format!("<t:FolderId Id=\"{}\"/>", escape(id)),
            None => "<t:DistinguishedFolderId Id=\"sentitems\"/>".to_owned(),
        },
        from = escape(&envelope_to.from),
        to = recipients("ToRecipients", &to_final),
        cc = recipients("CcRecipients", &cc_final),
        bcc = recipients("BccRecipients", &bcc_final)
    )))
}

pub(super) fn document(bytes: &[u8]) -> Result<Document<'_>, EwsError> {
    if bytes.len() > super::http::MAX_RESPONSE {
        return Err(EwsError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| EwsError::Protocol)?;
    Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 250_000,
            ..ParsingOptions::default()
        },
    )
    .map_err(|_| EwsError::Protocol)
}

fn child<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|child| child.has_tag_name((ns, name)))
}

fn response<'a>(document: &'a Document<'a>, name: &str) -> Result<Node<'a, 'a>, EwsError> {
    let messages = response_messages(document, name)?;
    let mut responses = messages.children().filter(|node| node.is_element());
    let response = responses.next().ok_or(EwsError::Protocol)?;
    if responses.next().is_some() {
        return Err(EwsError::Protocol);
    }
    check_response(response, name)?;
    Ok(response)
}

fn response_messages<'a>(document: &'a Document<'a>, name: &str) -> Result<Node<'a, 'a>, EwsError> {
    let root = document.root_element();
    if !root.has_tag_name((SOAP, "Envelope")) {
        return Err(EwsError::Protocol);
    }
    let body = child(root, SOAP, "Body").ok_or(EwsError::Protocol)?;
    let operation = name.strip_suffix("Message").ok_or(EwsError::Protocol)?;
    let response = child(body, MESSAGES, operation).ok_or(EwsError::Protocol)?;
    child(response, MESSAGES, "ResponseMessages").ok_or(EwsError::Protocol)
}

fn check_response(response: Node<'_, '_>, name: &str) -> Result<(), EwsError> {
    if !response.has_tag_name((MESSAGES, name)) {
        return Err(EwsError::Protocol);
    }
    let code = child(response, MESSAGES, "ResponseCode")
        .and_then(|node| node.text())
        .ok_or(EwsError::Protocol)?;
    if response.attribute("ResponseClass") != Some("Success") || code != "NoError" {
        return Err(server_error(code));
    }
    Ok(())
}

pub(super) struct Recipients {
    pub id: String,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
}

pub(super) fn parse_recipients(
    bytes: &[u8],
    expected: &[&str],
) -> Result<Vec<Recipients>, EwsError> {
    let doc = document(bytes)?;
    let messages = response_messages(&doc, "GetItemResponseMessage")?;
    let responses: Vec<_> = messages.children().filter(Node::is_element).collect();
    if responses.len() != expected.len() {
        return Err(EwsError::Protocol);
    }
    let mut result = Vec::new();
    for (response, expected_id) in responses.into_iter().zip(expected) {
        match check_response(response, "GetItemResponseMessage") {
            // An item can disappear between FindItem and this metadata fetch.
            // Preserve its search result until the next authoritative scan.
            Err(EwsError::NotFound) => continue,
            other => other?,
        }
        let items = child(response, MESSAGES, "Items").ok_or(EwsError::Protocol)?;
        let mut items = items.children().filter(Node::is_element);
        let item = items.next().ok_or(EwsError::Protocol)?;
        if items.next().is_some() {
            return Err(EwsError::Protocol);
        }
        let (id, _) = identifier(item, "ItemId")?;
        if id != *expected_id {
            return Err(EwsError::Protocol);
        }
        result.push(Recipients {
            id,
            to: mailboxes(item, "ToRecipients"),
            cc: mailboxes(item, "CcRecipients"),
            reply_to: mailboxes(item, "ReplyTo"),
        });
    }
    Ok(result)
}

fn server_error(code: &str) -> EwsError {
    match code {
        "ErrorItemNotFound" => EwsError::NotFound,
        "ErrorAccessDenied" | "ErrorInvalidClientAccessTokenRequest" | "ErrorInvalidUserInfo" => {
            EwsError::Authentication
        }
        "ErrorServerBusy"
        | "ErrorExceededConnectionCount"
        | "ErrorMailboxStoreUnavailable"
        | "ErrorChangeKeyRequired"
        | "ErrorInvalidChangeKey"
        | "ErrorIrresolvableConflict"
        | "ErrorInvalidExtendedProperty"
        | "ErrorInvalidPropertyRequest"
        | "ErrorInvalidPropertyForOperation"
        | "ErrorUnsupportedPathForQuery"
        | "ErrorInvalidRestriction"
        | "ErrorInvalidIdMalformed"
        | "ErrorMessageSizeExceeded"
        | "ErrorQuotaExceeded"
        | "ErrorInvalidRecipients"
        | "ErrorSendAsDenied"
        | "ErrorRecipientNotFound"
        | "ErrorOperationNotAllowedWithPublicFolderRoot"
        | "ErrorInvalidFolderTypeForOperation"
        | "ErrorFolderNotFound"
        | "ErrorFolderExists"
        | "ErrorDeleteDistinguishedFolder"
        | "ErrorMoveCopyFailed"
        | "ErrorInvalidFolderId"
        | "ErrorInvalidRequest"
        | "ErrorNonExistentMailbox"
        | "ErrorSubscriptionNotFound"
        | "ErrorInvalidSubscription"
        | "ErrorInvalidSubscriptionRequest"
        | "ErrorSubscriptionAccessDenied"
        | "ErrorExceededSubscriptionCount"
        | "ErrorConnectionFailed"
        | "ErrorSchemaValidation"
        | "ErrorInvalidServerVersion" => EwsError::Server {
            code: code.to_owned(),
        },
        _ => EwsError::Server {
            code: "ErrorUnknown".into(),
        },
    }
}

pub(super) fn check(bytes: &[u8], name: &str) -> Result<(), EwsError> {
    let doc = document(bytes)?;
    response(&doc, name).map(|_| ())
}

fn text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, TYPES, name)
        .and_then(|node| node.text())
        .map(|value| value.chars().take(16_384).collect())
}

fn identifier(node: Node<'_, '_>, name: &str) -> Result<(String, Option<String>), EwsError> {
    let node = child(node, TYPES, name).ok_or(EwsError::Protocol)?;
    let id = node
        .attribute("Id")
        .filter(|id| !id.is_empty() && id.len() <= 8192)
        .ok_or(EwsError::Protocol)?;
    let key = node
        .attribute("ChangeKey")
        .filter(|key| key.len() <= 8192)
        .map(str::to_owned);
    Ok((id.into(), key))
}

fn page_offset(root: Node<'_, '_>, offset: usize, count: usize) -> Result<Option<usize>, EwsError> {
    match root.attribute("IncludesLastItemInRange") {
        Some("true") | Some("1") => Ok(None),
        Some("false") | Some("0") => {
            let next = root
                .attribute("IndexedPagingOffset")
                .and_then(|value| value.parse::<usize>().ok())
                .ok_or(EwsError::Protocol)?;
            if count == 0 || next <= offset || next > 1_000_000 {
                return Err(EwsError::Protocol);
            }
            Ok(Some(next))
        }
        _ => Err(EwsError::Protocol),
    }
}

pub(super) fn parse_folders(
    bytes: &[u8],
    offset: usize,
) -> Result<(Vec<EwsFolder>, Option<usize>), EwsError> {
    let doc = document(bytes)?;
    let response = response(&doc, "FindFolderResponseMessage")?;
    let root = child(response, MESSAGES, "RootFolder").ok_or(EwsError::Protocol)?;
    let nodes = child(root, TYPES, "Folders").ok_or(EwsError::Protocol)?;
    let mut folders = Vec::new();
    let mut count = 0;
    for node in nodes.children().filter(Node::is_element) {
        if node.tag_name().namespace() != Some(TYPES) {
            return Err(EwsError::Protocol);
        }
        count += 1;
        if count > 256 {
            return Err(EwsError::TooLarge);
        }
        // Calendar/task/contact/search folders are not regular mail folders.
        if node.tag_name().name() != "Folder" {
            continue;
        }
        if text(node, "FolderClass").is_some_and(|class| !class.starts_with("IPF.Note")) {
            continue;
        }
        let (id, _) = identifier(node, "FolderId")?;
        folders.push(EwsFolder {
            id,
            parent_id: identifier(node, "ParentFolderId").ok().map(|value| value.0),
            name: text(node, "DisplayName").unwrap_or_default(),
            role: None,
            total: text(node, "TotalCount")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            unread: text(node, "UnreadCount")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
        });
    }
    let next = page_offset(root, offset, count)?;
    Ok((folders, next))
}

/// Parses `(unread, total)` counts from a batched `GetFolder` request.
/// Folders missing remotely return `EwsError::NotFound` so callers can trigger
/// a directory refresh on the next round.
pub(super) fn parse_folder_counts(
    bytes: &[u8],
    expected: &[&str],
) -> Result<std::collections::HashMap<String, (u32, u32)>, EwsError> {
    let doc = document(bytes)?;
    let messages = response_messages(&doc, "GetFolderResponseMessage")?;
    let responses: Vec<_> = messages.children().filter(Node::is_element).collect();
    if responses.len() != expected.len() {
        return Err(EwsError::Protocol);
    }
    let mut counts = std::collections::HashMap::with_capacity(expected.len());
    for (response, expected_id) in responses.into_iter().zip(expected) {
        match check_response(response, "GetFolderResponseMessage") {
            Ok(()) => {}
            Err(EwsError::Server { code }) if code == "ErrorFolderNotFound" => {
                return Err(EwsError::NotFound);
            }
            Err(error) => return Err(error),
        }
        let folders = child(response, MESSAGES, "Folders").ok_or(EwsError::Protocol)?;
        let mut nodes = folders.children().filter(Node::is_element);
        let folder = nodes.next().ok_or(EwsError::Protocol)?;
        if nodes.next().is_some() {
            return Err(EwsError::Protocol);
        }
        let returned_id = child(folder, TYPES, "FolderId")
            .and_then(|node| node.attribute("Id"))
            .ok_or(EwsError::Protocol)?;
        if returned_id != *expected_id {
            return Err(EwsError::Protocol);
        }
        let total = text(folder, "TotalCount")
            .and_then(|value| value.parse().ok())
            .ok_or(EwsError::Protocol)?;
        let unread = text(folder, "UnreadCount")
            .and_then(|value| value.parse().ok())
            .ok_or(EwsError::Protocol)?;
        counts.insert((*expected_id).to_owned(), (unread, total));
    }
    Ok(counts)
}

/// One result per requested folder, in request order. A malformed or
/// mislabelled reply fails the whole call; a refused id fails only itself.
pub(super) fn folder_ids(
    bytes: &[u8],
    expected: usize,
) -> Result<Vec<Result<String, EwsError>>, EwsError> {
    let doc = document(bytes)?;
    let messages = response_messages(&doc, "GetFolderResponseMessage")?;
    let responses: Vec<_> = messages.children().filter(Node::is_element).collect();
    if responses.len() != expected {
        return Err(EwsError::Protocol);
    }
    let mut result = Vec::with_capacity(expected);
    for response in responses {
        if let Err(error) = check_response(response, "GetFolderResponseMessage") {
            if error == EwsError::Protocol {
                return Err(error);
            }
            result.push(Err(error));
            continue;
        }
        let folders = child(response, MESSAGES, "Folders").ok_or(EwsError::Protocol)?;
        let folder = folders
            .children()
            .find(Node::is_element)
            .ok_or(EwsError::Protocol)?;
        result.push(Ok(identifier(folder, "FolderId")?.0));
    }
    Ok(result)
}

/// EWS serializes MAPI property tags as either decimal or hexadecimal numbers.
fn binary_property(folder: Node<'_, '_>, tag: u16) -> Option<Vec<u8>> {
    let mut value = None;
    for property in folder
        .children()
        .filter(|n| n.has_tag_name((TYPES, "ExtendedProperty")))
    {
        let mut fields = property.children().filter(Node::is_element);
        let field = fields.next()?;
        if !field.has_tag_name((TYPES, "ExtendedFieldURI")) {
            return None;
        }
        let raw = field.attribute("PropertyTag")?;
        let number = match raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            Some(hex) if hex.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
                u16::from_str_radix(hex, 16).ok()?
            }
            None if raw.bytes().all(|byte| byte.is_ascii_digit()) => raw.parse::<u16>().ok()?,
            _ => return None,
        };
        if number != tag {
            continue;
        }
        let data = fields.next()?;
        if value.is_some()
            || field.attribute("PropertyType") != Some("Binary")
            || !data.has_tag_name((TYPES, "Value"))
            || fields.next().is_some()
            || data.children().count() != 1
        {
            return None;
        }
        let encoded = data.text()?;
        if encoded.is_empty() || encoded.len() > 8192 {
            return None;
        }
        value = Some(STANDARD.decode(encoded).ok()?);
    }
    value
}

fn integer_property(item: Node<'_, '_>, tag: u16) -> Option<i32> {
    let mut value = None;
    for property in item
        .children()
        .filter(|n| n.has_tag_name((TYPES, "ExtendedProperty")))
    {
        let mut fields = property.children().filter(Node::is_element);
        let field = fields.next()?;
        if !field.has_tag_name((TYPES, "ExtendedFieldURI")) {
            continue;
        }
        let Some(raw) = field.attribute("PropertyTag") else {
            continue;
        };
        let number = match raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            Some(hex) if hex.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
                u16::from_str_radix(hex, 16).ok()
            }
            None if raw.bytes().all(|byte| byte.is_ascii_digit()) => raw.parse::<u16>().ok(),
            _ => None,
        };
        if number != Some(tag) || field.attribute("PropertyType") != Some("Integer") {
            continue;
        }
        let Some(data) = fields.next() else {
            continue;
        };
        if !data.has_tag_name((TYPES, "Value")) {
            continue;
        }
        if let Some(parsed) = data.text().and_then(|raw| raw.trim().parse::<i32>().ok()) {
            value = Some(parsed);
        }
    }
    value
}

/// Return no evidence for an unsupported shape or incomplete identities. Transport,
/// authentication and broken envelopes still invalidate the entire directory round.
pub(super) fn archive_entries(
    bytes: &[u8],
    inbox: &str,
    root: &str,
    candidates: &[&str],
) -> Result<Option<Vec<Vec<u8>>>, EwsError> {
    let doc = document(bytes)?;
    let messages = response_messages(&doc, "GetFolderResponseMessage")?;
    let expected = [inbox, root].into_iter().chain(candidates.iter().copied());
    let mut folders = Vec::new();
    let mut unavailable = false;
    for message in messages.children().filter(Node::is_element) {
        match check_response(message, "GetFolderResponseMessage") {
            Ok(()) => {}
            Err(EwsError::NotFound) => {
                unavailable = true;
                continue;
            }
            Err(EwsError::Server { code })
                if matches!(
                    code.as_str(),
                    "ErrorFolderNotFound"
                        | "ErrorInvalidExtendedProperty"
                        | "ErrorInvalidPropertyRequest"
                        | "ErrorInvalidPropertyForOperation"
                        | "ErrorInvalidRequest"
                ) =>
            {
                unavailable = true;
                continue;
            }
            Err(error) => return Err(error),
        }
        let rows = child(message, MESSAGES, "Folders").ok_or(EwsError::Protocol)?;
        let mut rows = rows.children().filter(Node::is_element);
        let folder = rows.next().ok_or(EwsError::Protocol)?;
        if rows.next().is_some() || !folder.has_tag_name((TYPES, "Folder")) {
            return Err(EwsError::Protocol);
        }
        folders.push(folder);
    }
    // Check every response first: an optional rejection must not mask a later auth error.
    if unavailable {
        return Ok(None);
    }
    if folders.len() != candidates.len() + 2 {
        return Err(EwsError::Protocol);
    }
    let mut entries = Vec::new();
    for (index, (folder, id)) in folders.into_iter().zip(expected).enumerate() {
        let mut ids = folder
            .children()
            .filter(|n| n.has_tag_name((TYPES, "FolderId")));
        if ids.next().and_then(|n| n.attribute("Id")) != Some(id) || ids.next().is_some() {
            return Ok(None);
        }
        // The raw parent is verified by the msgfolderroot ID above.
        if index == 1 {
            continue;
        }
        let Some(entry) = binary_property(folder, if index == 0 { 0x35ff } else { 0x0fff }) else {
            return Ok(None);
        };
        entries.push(entry);
    }
    Ok(Some(entries))
}

fn mailboxes(node: Node<'_, '_>, name: &str) -> Vec<MailAddress> {
    child(node, TYPES, name)
        .into_iter()
        .flat_map(|node| node.children())
        .filter(|node| node.has_tag_name((TYPES, "Mailbox")))
        .filter_map(|node| {
            Some(MailAddress {
                name: text(node, "Name")
                    .as_deref()
                    .and_then(crate::mail::encoded_word::decode_display_name),
                address: text(node, "EmailAddress")?,
            })
        })
        .collect()
}

pub(super) fn parse_items(bytes: &[u8], offset: usize) -> Result<EwsPage, EwsError> {
    let doc = document(bytes)?;
    let response = response(&doc, "FindItemResponseMessage")?;
    let root = child(response, MESSAGES, "RootFolder").ok_or(EwsError::Protocol)?;
    let nodes = child(root, TYPES, "Items").ok_or(EwsError::Protocol)?;
    let mut items = Vec::new();
    let mut count = 0;
    for node in nodes.children().filter(Node::is_element) {
        if node.tag_name().namespace() != Some(TYPES) {
            return Err(EwsError::Protocol);
        }
        count += 1;
        if count > 500 {
            return Err(EwsError::TooLarge);
        }
        // Meeting invitations also carry Message fields; unrelated items don't.
        if !matches!(
            node.tag_name().name(),
            "Message" | "MeetingRequest" | "MeetingCancellation" | "MeetingResponse"
        ) {
            continue;
        }
        let (id, change_key) = identifier(node, "ItemId")?;
        let date = |name| {
            text(node, name)
                .and_then(|value| DateTime::parse_from_rfc3339(&value).ok())
                .map(|value| value.with_timezone(&Utc))
        };
        let icon_index = integer_property(node, 0x1080);
        let last_verb = integer_property(node, 0x1081);
        let is_replied = icon_index == Some(261) || matches!(last_verb, Some(102 | 103));
        let is_forwarded = icon_index == Some(262) || last_verb == Some(104);
        items.push(EwsItem {
            id,
            change_key,
            internet_message_id: text(node, "InternetMessageId"),
            subject: text(node, "Subject").unwrap_or_default(),
            from: mailboxes(node, "From").into_iter().next(),
            to: mailboxes(node, "ToRecipients"),
            cc: mailboxes(node, "CcRecipients"),
            reply_to: mailboxes(node, "ReplyTo"),
            received_at: date("DateTimeReceived"),
            sent_at: date("DateTimeSent"),
            is_read: text(node, "IsRead").is_some_and(|value| value == "true" || value == "1"),
            is_flagged: child(node, TYPES, "Flag")
                .and_then(|flag| text(flag, "FlagStatus"))
                .is_some_and(|flag| flag == "Flagged" || flag == "Complete"),
            is_replied,
            is_forwarded,
            size: text(node, "Size")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            has_attachments: text(node, "HasAttachments").and_then(|value| match value.as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            }),
            preview: None,
            in_reply_to: text(node, "InReplyTo"),
            references: text(node, "References"),
        });
    }
    let total_in_view = root
        .attribute("TotalItemsInView")
        .and_then(|value| value.parse::<usize>().ok());
    Ok(EwsPage {
        items,
        scanned: count,
        next_offset: page_offset(root, offset, count)?,
        total_in_view,
    })
}

fn get_item<'a>(doc: &'a Document<'a>) -> Result<Node<'a, 'a>, EwsError> {
    let response = response(doc, "GetItemResponseMessage")?;
    child(response, MESSAGES, "Items")
        .and_then(|items| items.children().find(Node::is_element))
        .ok_or(EwsError::Protocol)
}

pub(super) fn parse_mime(
    bytes: &[u8],
    limit: usize,
    id: &str,
    _key: Option<&str>,
    attempt: &mut crate::mail::MimeAttempt,
) -> Result<Vec<u8>, EwsError> {
    let doc = document(bytes)?;
    let item = match get_item(&doc) {
        Err(EwsError::Server { code })
            if matches!(
                code.as_str(),
                "ErrorInvalidChangeKey" | "ErrorChangeKeyRequired" | "ErrorIrresolvableConflict"
            ) =>
        {
            return Err(EwsError::NotFound);
        }
        Err(EwsError::Server { code })
            if matches!(
                code.as_str(),
                "ErrorServerBusy" | "ErrorExceededConnectionCount" | "ErrorMailboxStoreUnavailable"
            ) =>
        {
            let ms = doc
                .descendants()
                .find(|n| n.is_element() && n.attribute("Name") == Some("BackOffMilliseconds"))
                .and_then(|n| n.text())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1000);
            attempt.retry_after = Some(std::time::Duration::from_millis(ms));
            return Err(EwsError::Server { code });
        }
        other => other?,
    };
    if let Some(item_id) = child(item, TYPES, "ItemId")
        && item_id.attribute("Id") != Some(id)
    {
        return Err(EwsError::NotFound);
    }
    let encoded = child(item, TYPES, "MimeContent")
        .and_then(|node| node.text())
        .ok_or(EwsError::Protocol)?;
    let mut compact = Vec::new();
    for byte in encoded.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
        if compact.len() > limit.saturating_add(2) / 3 * 4 + 4 {
            return Err(EwsError::TooLarge);
        }
        compact.push(byte);
    }
    let mime = STANDARD.decode(&compact).map_err(|_| EwsError::Protocol)?;
    if mime.len() > limit {
        return Err(EwsError::TooLarge);
    }
    if mime.is_empty() {
        return Err(EwsError::Protocol);
    }
    Ok(mime)
}

/// One result per requested item, in request order. A whole-response error
/// fails the call; an item the server refused (gone, busy) fails only itself.
pub(super) fn parse_previews(
    bytes: &[u8],
    expected: &[&str],
    limit: usize,
) -> Result<Vec<Result<Option<String>, EwsError>>, EwsError> {
    let doc = document(bytes)?;
    let messages = response_messages(&doc, "GetItemResponseMessage")?;
    let responses: Vec<_> = messages.children().filter(Node::is_element).collect();
    if responses.len() != expected.len() {
        return Err(EwsError::Protocol);
    }
    let mut result = Vec::with_capacity(expected.len());
    for (response, expected_id) in responses.into_iter().zip(expected) {
        if let Err(error) = check_response(response, "GetItemResponseMessage") {
            // A mislabelled element is a broken reply, not one refused item.
            if error == EwsError::Protocol {
                return Err(error);
            }
            result.push(Err(error));
            continue;
        }
        let items = child(response, MESSAGES, "Items").ok_or(EwsError::Protocol)?;
        let mut items = items.children().filter(Node::is_element);
        let item = items.next().ok_or(EwsError::Protocol)?;
        if items.next().is_some() {
            return Err(EwsError::Protocol);
        }
        let (id, _) = identifier(item, "ItemId")?;
        if id != *expected_id {
            return Err(EwsError::Protocol);
        }
        result.push(preview_body(item, limit));
    }
    Ok(result)
}

fn preview_body(item: Node<'_, '_>, limit: usize) -> Result<Option<String>, EwsError> {
    let Some(body) = child(item, TYPES, "Body") else {
        return Ok(None);
    };
    if body.attribute("BodyType") != Some("Text") {
        return Err(EwsError::Protocol);
    }
    let preview: String = body
        .text()
        .unwrap_or_default()
        .chars()
        .take(limit.min(4096))
        .collect();
    Ok((!preview.is_empty()).then_some(preview))
}

/// Outcome of one SOAP envelope received on a `GetStreamingEvents` HTTP stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamingEnvelope {
    /// One or more inbox change notifications (or `MoreEvents`) arrived.
    Changed,
    /// Periodic keepalive heartbeat (`ConnectionStatus = OK` with no changes).
    Heartbeat,
    /// Server cleanly closed the streaming window (`ConnectionStatus = Closed`).
    Closed { changed: bool },
}

pub(super) fn subscribe_streaming_inbox() -> String {
    envelope(
        concat!(
            "<m:Subscribe><m:StreamingSubscriptionRequest>",
            "<t:FolderIds><t:DistinguishedFolderId Id=\"inbox\"/></t:FolderIds>",
            "<t:EventTypes>",
            "<t:EventType>NewMailEvent</t:EventType>",
            "<t:EventType>CreatedEvent</t:EventType>",
            "<t:EventType>DeletedEvent</t:EventType>",
            "<t:EventType>ModifiedEvent</t:EventType>",
            "<t:EventType>MovedEvent</t:EventType>",
            "<t:EventType>CopiedEvent</t:EventType>",
            "</t:EventTypes>",
            "</m:StreamingSubscriptionRequest></m:Subscribe>"
        )
        .to_owned(),
    )
}

pub(super) fn parse_subscription_id(bytes: &[u8]) -> Result<String, EwsError> {
    let doc = document(bytes)?;
    let msg = response(&doc, "SubscribeResponseMessage")?;
    let id = child(msg, MESSAGES, "SubscriptionId")
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control))
        .ok_or(EwsError::Protocol)?;
    Ok(id.to_owned())
}

pub(super) fn get_streaming_events(subscription_id: &str, timeout_minutes: u8) -> String {
    let clamped = timeout_minutes.clamp(1, 30);
    envelope(format!(
        concat!(
            "<m:GetStreamingEvents>",
            "<m:SubscriptionIds><t:SubscriptionId>{}</t:SubscriptionId></m:SubscriptionIds>",
            "<m:ConnectionTimeout>{}</m:ConnectionTimeout>",
            "</m:GetStreamingEvents>"
        ),
        escape(subscription_id),
        clamped
    ))
}

pub(super) fn unsubscribe(subscription_id: &str) -> String {
    envelope(format!(
        "<m:Unsubscribe><m:SubscriptionId>{}</m:SubscriptionId></m:Unsubscribe>",
        escape(subscription_id)
    ))
}

pub(super) fn parse_streaming_envelope(bytes: &[u8]) -> Result<StreamingEnvelope, EwsError> {
    let trimmed = trim_envelope_prefix(bytes);
    let doc = document(trimmed)?;
    let msg = response(&doc, "GetStreamingEventsResponseMessage")?;
    let mut changed = false;
    if let Some(notifications) = child(msg, MESSAGES, "Notifications") {
        for notification in notifications.children().filter(|n| {
            n.has_tag_name((TYPES, "Notification")) || n.has_tag_name((MESSAGES, "Notification"))
        }) {
            for event in notification.children().filter(Node::is_element) {
                if event.tag_name().namespace() != Some(TYPES) {
                    continue;
                }
                match event.tag_name().name() {
                    "NewMailEvent" | "CreatedEvent" | "DeletedEvent" | "ModifiedEvent"
                    | "MovedEvent" | "CopiedEvent" => {
                        changed = true;
                    }
                    "MoreEvents" => {
                        if event
                            .text()
                            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
                        {
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let status = child(msg, MESSAGES, "ConnectionStatus")
        .and_then(|node| node.text())
        .map(str::trim);
    match status {
        Some("Closed") => Ok(StreamingEnvelope::Closed { changed }),
        Some("OK") | None => Ok(if changed {
            StreamingEnvelope::Changed
        } else {
            StreamingEnvelope::Heartbeat
        }),
        Some(_) => Err(EwsError::Protocol),
    }
}

fn trim_envelope_prefix(mut bytes: &[u8]) -> &[u8] {
    loop {
        if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            bytes = rest;
            continue;
        }
        if let Some((first, rest)) = bytes.split_first()
            && first.is_ascii_whitespace()
        {
            bytes = rest;
            continue;
        }
        return bytes;
    }
}

#[cfg(test)]
mod count_tests {
    #[test]
    fn attachment_evidence_requires_an_explicit_value() {
        for flag in [Some(true), None, Some(false)] {
            let field = flag
                .map(|value| format!("<t:HasAttachments>{value}</t:HasAttachments>"))
                .unwrap_or_default();
            let xml = format!(
                r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" xmlns:m="{}" xmlns:t="{}"><s:Body><m:FindItemResponse><m:ResponseMessages><m:FindItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:RootFolder IncludesLastItemInRange="true"><t:Items><t:Message><t:ItemId Id="same" ChangeKey="K1"/><t:Subject>Same</t:Subject><t:DateTimeReceived>2026-11-16T10:00:00Z</t:DateTimeReceived>{field}</t:Message></t:Items></m:RootFolder></m:FindItemResponseMessage></m:ResponseMessages></m:FindItemResponse></s:Body></s:Envelope>"#,
                MESSAGES, TYPES
            );
            assert_eq!(
                parse_items(xml.as_bytes(), 0).unwrap().items[0].has_attachments,
                flag
            );
        }
    }

    #[test]
    fn deletion_and_mime_fetch_omit_flag_rotated_change_key() {
        let deleted = super::delete("item", Some("K&1"), false);
        assert!(deleted.contains(r#"Id="item""#));
        assert!(!deleted.contains("ChangeKey="));
        let fetched = super::get_mime("item", Some("K&1"));
        assert!(fetched.contains(r#"Id="item""#));
        assert!(!fetched.contains("ChangeKey="));
        assert!(!super::delete("item", None, true).contains("ChangeKey="));
    }
    use super::*;

    fn envelope(body: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/">
              <s:Body>
                <m:GetFolderResponse xmlns:m="{MESSAGES}" xmlns:t="{TYPES}">
                  <m:ResponseMessages>{body}</m:ResponseMessages>
                </m:GetFolderResponse>
              </s:Body>
            </s:Envelope>"#
        )
        .into_bytes()
    }

    #[test]
    fn mime_response_checks_item_identity_and_backoff() {
        let wrap = |body: &str| {
            String::from_utf8(envelope(body))
                .unwrap()
                .replace("GetFolderResponse", "GetItemResponse")
        };
        let mut attempt = crate::mail::MimeAttempt::default();
        let ok = wrap(
            r#"<m:GetItemResponseMessage ResponseClass="Success"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Message><t:ItemId Id="i1" ChangeKey="v2"/><t:MimeContent>YWJj</t:MimeContent></t:Message></m:Items></m:GetItemResponseMessage>"#,
        );
        assert_eq!(
            parse_mime(ok.as_bytes(), 10, "i1", Some("v2"), &mut attempt).unwrap(),
            b"abc"
        );
        // Flag toggles rotate ChangeKey on Exchange without changing MIME identity.
        assert_eq!(
            parse_mime(ok.as_bytes(), 10, "i1", Some("v1"), &mut attempt).unwrap(),
            b"abc"
        );
        assert!(matches!(
            parse_mime(ok.as_bytes(), 10, "i2", Some("v2"), &mut attempt),
            Err(EwsError::NotFound)
        ));
        let busy = wrap(
            r#"<m:GetItemResponseMessage ResponseClass="Error"><m:ResponseCode>ErrorServerBusy</m:ResponseCode><m:MessageXml><t:Value Name="BackOffMilliseconds">120000</t:Value></m:MessageXml></m:GetItemResponseMessage>"#,
        );
        let stale = busy.replace("ErrorServerBusy", "ErrorInvalidChangeKey");
        assert!(matches!(
            parse_mime(stale.as_bytes(), 10, "i1", None, &mut attempt),
            Err(EwsError::NotFound)
        ));
        assert!(attempt.retry_after.is_none());
        assert!(parse_mime(busy.as_bytes(), 10, "i1", None, &mut attempt).is_err());
        assert_eq!(
            attempt.retry_after,
            Some(std::time::Duration::from_secs(120))
        );
    }

    #[test]
    fn parse_folder_counts_validates_id_and_required_count_tags() {
        let ok = envelope(
            r#"<m:GetFolderResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Folders>
                   <t:Folder>
                     <t:FolderId Id="f-inbox" ChangeKey="ck1"/>
                     <t:TotalCount>12</t:TotalCount>
                     <t:UnreadCount>3</t:UnreadCount>
                   </t:Folder>
                 </m:Folders>
               </m:GetFolderResponseMessage>"#,
        );
        let parsed = parse_folder_counts(&ok, &["f-inbox"]).unwrap();
        assert_eq!(parsed.get("f-inbox"), Some(&(3, 12)));

        let mismatched = envelope(
            r#"<m:GetFolderResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Folders>
                   <t:Folder>
                     <t:FolderId Id="f-other" ChangeKey="ck1"/>
                     <t:TotalCount>12</t:TotalCount>
                     <t:UnreadCount>3</t:UnreadCount>
                   </t:Folder>
                 </m:Folders>
               </m:GetFolderResponseMessage>"#,
        );
        assert_eq!(
            parse_folder_counts(&mismatched, &["f-inbox"]),
            Err(EwsError::Protocol)
        );

        let missing_counts = envelope(
            r#"<m:GetFolderResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Folders>
                   <t:Folder>
                     <t:FolderId Id="f-inbox" ChangeKey="ck1"/>
                   </t:Folder>
                 </m:Folders>
               </m:GetFolderResponseMessage>"#,
        );
        assert_eq!(
            parse_folder_counts(&missing_counts, &["f-inbox"]),
            Err(EwsError::Protocol)
        );

        let not_found = envelope(
            r#"<m:GetFolderResponseMessage ResponseClass="Error">
                 <m:ResponseCode>ErrorFolderNotFound</m:ResponseCode>
               </m:GetFolderResponseMessage>"#,
        );
        assert_eq!(
            parse_folder_counts(&not_found, &["f-inbox"]),
            Err(EwsError::NotFound)
        );
    }

    fn streaming_envelope(inner: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/">
              <s:Body>
                <m:GetStreamingEventsResponse xmlns:m="{MESSAGES}" xmlns:t="{TYPES}">
                  <m:ResponseMessages>{inner}</m:ResponseMessages>
                </m:GetStreamingEventsResponse>
              </s:Body>
            </s:Envelope>"#
        )
        .into_bytes()
    }

    #[test]
    fn parse_streaming_envelope_handles_heartbeats_events_closed_and_errors() {
        let hb = streaming_envelope(
            r#"<m:GetStreamingEventsResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Notifications><t:Notification><t:StatusEvent/></t:Notification></m:Notifications>
                 <m:ConnectionStatus>OK</m:ConnectionStatus>
               </m:GetStreamingEventsResponseMessage>"#,
        );
        assert_eq!(
            parse_streaming_envelope(&hb),
            Ok(StreamingEnvelope::Heartbeat)
        );

        let new_mail = streaming_envelope(
            r#"<m:GetStreamingEventsResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Notifications><t:Notification><t:SubscriptionId>sub-1</t:SubscriptionId><t:NewMailEvent/></t:Notification></m:Notifications>
                 <m:ConnectionStatus>OK</m:ConnectionStatus>
               </m:GetStreamingEventsResponseMessage>"#,
        );
        assert_eq!(
            parse_streaming_envelope(&new_mail),
            Ok(StreamingEnvelope::Changed)
        );

        let closed_with_change = streaming_envelope(
            r#"<m:GetStreamingEventsResponseMessage ResponseClass="Success">
                 <m:ResponseCode>NoError</m:ResponseCode>
                 <m:Notifications><t:Notification><t:MoreEvents>true</t:MoreEvents></t:Notification></m:Notifications>
                 <m:ConnectionStatus>Closed</m:ConnectionStatus>
               </m:GetStreamingEventsResponseMessage>"#,
        );
        assert_eq!(
            parse_streaming_envelope(&closed_with_change),
            Ok(StreamingEnvelope::Closed { changed: true })
        );

        let expired = streaming_envelope(
            r#"<m:GetStreamingEventsResponseMessage ResponseClass="Error">
                 <m:ResponseCode>ErrorSubscriptionNotFound</m:ResponseCode>
               </m:GetStreamingEventsResponseMessage>"#,
        );
        assert_eq!(
            parse_streaming_envelope(&expired),
            Err(EwsError::Server {
                code: "ErrorSubscriptionNotFound".into()
            })
        );

        let dtd = b"<!DOCTYPE foo [<!ENTITY x \"y\">]><s:Envelope/>";
        assert_eq!(parse_streaming_envelope(dtd), Err(EwsError::Protocol));
    }
}
