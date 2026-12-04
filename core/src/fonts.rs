//! Installed font families offered by the appearance settings.
//!
//! Enumeration is a host capability and stays in the desktop host; this module
//! only owns the payload that crosses IPC so the frontend never invents family
//! names and the stored `font-family` value is always one the system reported.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One installed font family.
///
/// `family` is the CSS `font-family` name to store, while `label` is what the
/// picker shows (the localized family name when the font provides one).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SystemFont {
    pub family: String,
    pub label: String,
}
