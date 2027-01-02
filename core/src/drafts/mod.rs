//! Local drafts: storage-independent types, validation and reply / forward
//! generation. Persistence lives in `storage::drafts`; the service methods are
//! on `AccountService` and `MailxCore`.
pub mod attachments;
pub(crate) mod body;
pub(crate) mod compose;
pub mod mailto;
pub(crate) mod markdown;
pub(crate) mod signature_profile;
pub mod signatures;
pub mod templates;
pub mod types;
pub(crate) mod validate;
pub mod variables;

#[cfg(test)]
mod tests;
