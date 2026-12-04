//! Lists the font families installed on this machine for the appearance picker.
//!
//! The list is read from the operating system once per process. Installing a
//! font therefore becomes visible after restarting the app, which is enough for
//! a settings picker and avoids watching font directories.
//!
//! `fontdb` scans the platform font locations; on macOS it does not look in
//! `/System/Library/Fonts/Supplemental`, where everyday faces such as Arial,
//! Georgia and Times New Roman live, so that directory is added explicitly.
//! Faces without a usable family name and private system families (`.SF NS`,
//! `.LastResort`, …) are skipped: they cannot be chosen meaningfully and would
//! only add noise.

use mailx_core::{SupportedLocale, SystemFont};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Every installed family, sorted by the name shown in the picker.
pub(crate) fn system_fonts() -> Vec<SystemFont> {
    static FONTS: OnceLock<Vec<SystemFont>> = OnceLock::new();
    FONTS.get_or_init(load).clone()
}

fn load() -> Vec<SystemFont> {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    #[cfg(target_os = "macos")]
    database.load_fonts_dir("/System/Library/Fonts/Supplemental");

    let prefer_chinese = crate::locale::system_locale() == SupportedLocale::ZhCn;
    collect(&database, prefer_chinese)
}

/// Turns the font database into one entry per family. Split from [`load`] so the
/// name selection and filtering can be tested without the machine's own fonts.
fn collect(database: &fontdb::Database, prefer_chinese: bool) -> Vec<SystemFont> {
    let mut families: BTreeMap<String, SystemFont> = BTreeMap::new();
    for face in database.faces() {
        // fontdb guarantees the first family name is US English when the font
        // has one; otherwise the first localized name is the best available.
        let Some((family, _)) = face.families.first() else {
            continue;
        };
        let family = family.trim();
        if family.is_empty() || family.starts_with('.') {
            continue;
        }
        let label = if prefer_chinese {
            face.families
                .iter()
                .find(|(_, language)| is_simplified_chinese(*language))
                .map(|(name, _)| name.trim())
                .filter(|name| !name.is_empty())
        } else {
            None
        }
        .unwrap_or(family);
        families
            .entry(family.to_owned())
            .or_insert_with(|| SystemFont {
                family: family.to_owned(),
                label: label.to_owned(),
            });
    }
    let mut fonts: Vec<SystemFont> = families.into_values().collect();
    fonts.sort_by_cached_key(|font| (font.label.to_lowercase(), font.family.to_lowercase()));
    fonts
}

fn is_simplified_chinese(language: fontdb::Language) -> bool {
    matches!(
        language,
        fontdb::Language::Chinese_PeoplesRepublicOfChina | fontdb::Language::Chinese_Singapore
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdb::{FaceInfo, Language, Source, Stretch, Style, Weight};
    use std::sync::Arc;

    fn face(families: &[(&str, Language)]) -> FaceInfo {
        FaceInfo {
            id: fontdb::ID::dummy(),
            source: Source::Binary(Arc::new(Vec::<u8>::new())),
            index: 0,
            families: families
                .iter()
                .map(|(name, language)| ((*name).to_owned(), *language))
                .collect(),
            post_script_name: String::new(),
            style: Style::Normal,
            weight: Weight::NORMAL,
            stretch: Stretch::Normal,
            monospaced: false,
        }
    }

    fn database(faces: Vec<FaceInfo>) -> fontdb::Database {
        let mut database = fontdb::Database::new();
        for face in faces {
            database.push_face_info(face);
        }
        database
    }

    #[test]
    fn keeps_one_entry_per_family_and_uses_english_names_by_default() {
        let database = database(vec![
            face(&[("Georgia", Language::English_UnitedStates)]),
            face(&[
                ("Georgia", Language::English_UnitedStates),
                ("Georgia", Language::Chinese_PeoplesRepublicOfChina),
            ]),
            face(&[
                ("PingFang SC", Language::English_UnitedStates),
                ("苹方-简", Language::Chinese_PeoplesRepublicOfChina),
            ]),
        ]);
        let fonts = collect(&database, false);
        assert_eq!(
            fonts,
            vec![
                SystemFont {
                    family: "Georgia".into(),
                    label: "Georgia".into()
                },
                SystemFont {
                    family: "PingFang SC".into(),
                    label: "PingFang SC".into()
                },
            ]
        );
    }

    #[test]
    fn prefers_localized_labels_when_the_system_is_chinese() {
        let database = database(vec![
            face(&[
                ("PingFang SC", Language::English_UnitedStates),
                ("苹方-简", Language::Chinese_PeoplesRepublicOfChina),
            ]),
            // Traditional Chinese and English faces keep their own names.
            face(&[
                ("PingFang TC", Language::English_UnitedStates),
                ("苹方-繁", Language::Chinese_Taiwan),
            ]),
            face(&[("Helvetica", Language::English_UnitedStates)]),
        ]);
        let fonts = collect(&database, true);
        assert_eq!(
            fonts,
            vec![
                SystemFont {
                    family: "Helvetica".into(),
                    label: "Helvetica".into()
                },
                SystemFont {
                    family: "PingFang TC".into(),
                    label: "PingFang TC".into()
                },
                SystemFont {
                    family: "PingFang SC".into(),
                    label: "苹方-简".into()
                },
            ]
        );
    }

    #[test]
    fn skips_private_and_unnamed_families() {
        let database = database(vec![
            face(&[(".SF NS", Language::English_UnitedStates)]),
            face(&[("  ", Language::English_UnitedStates)]),
            face(&[]),
            face(&[("Menlo", Language::English_UnitedStates)]),
        ]);
        assert_eq!(
            collect(&database, false),
            vec![SystemFont {
                family: "Menlo".into(),
                label: "Menlo".into()
            }]
        );
    }

    #[test]
    fn sorts_by_the_visible_label() {
        let database = database(vec![
            face(&[
                ("Songti SC", Language::English_UnitedStates),
                ("宋体-简", Language::Chinese_PeoplesRepublicOfChina),
            ]),
            face(&[("Avenir", Language::English_UnitedStates)]),
            face(&[
                ("PingFang SC", Language::English_UnitedStates),
                ("苹方-简", Language::Chinese_PeoplesRepublicOfChina),
            ]),
        ]);
        let labels: Vec<String> = collect(&database, true)
            .into_iter()
            .map(|font| font.label)
            .collect();
        assert_eq!(labels, vec!["Avenir", "宋体-简", "苹方-简"]);
    }
}
