use super::*;
use tempfile::TempDir;

fn appearance(accent_color: &str, interface_font: &str) -> AppSettings {
    AppSettings {
        general: GeneralSettings::default(),
        network: NetworkSettings::default(),
        mail: MailSettings::default(),
        security: SecuritySettings::default(),
        layout: LayoutSettings::default(),
        notifications: NotificationSettings::default(),
        badge: BadgeSettings::default(),
        now: NowSettings::default(),
        profiles: ProfilesSettings::default(),
        mcp: McpSettings::default(),
        compose: ComposeSettings::default(),
        translation: TranslationSettings::default(),
        assistant: AssistantSettings::default(),
        ai: AiSettings::default(),
        appearance: AppearanceSettings {
            accent_color: accent_color.into(),
            interface_font: interface_font.into(),
            ..AppearanceSettings::default()
        },
    }
}

fn file_text(directory: &TempDir, name: &str) -> String {
    fs::read_to_string(directory.path().join(name)).unwrap()
}

#[test]
fn missing_file_yields_defaults_without_creating_anything() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    let snapshot = store.get().unwrap();
    assert_eq!(snapshot.settings, AppSettings::default());
    assert!(!snapshot.stored);
    assert!(!snapshot.recovered);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn profiles_persist_switches_and_keep_empty_profile_after_account_removal() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let open = || SettingsStore::open(directory.path()).unwrap();
    let store = open();
    assert_eq!(
        store.get().unwrap().settings.profiles,
        ProfilesSettings::default()
    );

    let id = Uuid::new_v4();
    let account_id = Uuid::new_v4();
    let patch = |value| serde_json::from_value::<SettingsPatch>(value).unwrap();
    let make_patch = serde_json::json!({"profiles":{
        "activeProfileId": id,
        "profiles":[{
            "id": id,
            "name": " Work ",
            "color": "#2563EB",
            "accountIds": [account_id, account_id],
            "defaultSenderAccountId": account_id
        }]
    }});
    let saved = store.patch(patch(make_patch)).unwrap().settings.profiles;
    assert_eq!(saved.active_profile_id, Some(id));
    assert_eq!(saved.profiles[0].account_ids, [account_id]);
    assert_eq!(saved.profiles[0].name, "Work");
    assert_eq!(saved.profiles[0].color, "#2563eb");
    let store = open();
    let snapshot = store.get().unwrap();
    assert_eq!(snapshot.settings.profiles, saved);
    assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
    assert!(!snapshot.recovered);

    let mut renamed = saved.profiles.clone();
    renamed[0].name = "Office".into();
    let snapshot = store
        .patch(patch(serde_json::json!({"profiles":{"profiles":renamed}})))
        .unwrap();
    assert_eq!(snapshot.settings.profiles.active_profile_id, Some(id));

    let cleaned = store
        .remove_account_from_profiles(&account_id.to_string())
        .unwrap()
        .unwrap()
        .settings
        .profiles;
    assert_eq!(cleaned.active_profile_id, Some(id));
    assert_eq!(cleaned.profiles[0].name, "Office");
    assert!(cleaned.profiles[0].account_ids.is_empty());
    assert!(cleaned.profiles[0].default_sender_account_id.is_none());
    assert_eq!(open().get().unwrap().settings.profiles, cleaned);

    let snapshot = store
        .patch(patch(
            serde_json::json!({"profiles":{"activeProfileId":null}}),
        ))
        .unwrap();
    assert!(snapshot.settings.profiles.active_profile_id.is_none());
    assert_eq!(snapshot.settings.profiles.profiles, cleaned.profiles);
    let snapshot = store
        .patch(patch(
            serde_json::json!({"profiles":{"activeProfileId":id}}),
        ))
        .unwrap();
    assert_eq!(snapshot.settings.profiles.active_profile_id, Some(id));
    let snapshot = store
        .patch(patch(serde_json::json!({"profiles":{"profiles":[]}})))
        .unwrap();
    assert!(snapshot.settings.profiles.profiles.is_empty());
    assert_eq!(snapshot.settings.profiles.active_profile_id, None);
    assert_eq!(snapshot.settings.profiles.shortcut_slots, [None]);
}

#[test]
fn profile_shortcut_slots_survive_legacy_upgrade_reorder_and_restart() {
    let directory = TempDir::new().unwrap();
    let account = Uuid::new_v4();
    let profiles: Vec<_> = (0..7)
        .map(|i| MailProfile {
            id: Uuid::new_v4(),
            name: format!("Profile {i}"),
            color: "#2563eb".into(),
            account_ids: vec![account],
            default_sender_account_id: None,
        })
        .collect();
    let original_slots: Vec<_> = profiles.iter().take(6).map(|p| Some(p.id)).collect();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({"version":1,"settings":{"profiles":{"profiles":profiles}}}).to_string(),
    )
    .unwrap();
    let open = || SettingsStore::open(directory.path()).unwrap();
    let store = open();
    assert_eq!(
        store.get().unwrap().settings.profiles.shortcut_slots,
        original_slots
    );

    let mut reordered = profiles.clone();
    reordered.reverse();
    reordered[5].name = "Renamed".into();
    let patch = |value| {
        serde_json::from_value::<SettingsPatch>(serde_json::json!({"profiles":value})).unwrap()
    };
    let snapshot = store
        .patch(patch(serde_json::json!({"profiles":reordered})))
        .unwrap();
    assert_eq!(snapshot.settings.profiles.shortcut_slots, original_slots);
    let store = open();
    assert_eq!(
        store.get().unwrap().settings.profiles,
        snapshot.settings.profiles
    );

    reordered.retain(|p| p.id != profiles[1].id);
    reordered.push(MailProfile {
        id: Uuid::new_v4(),
        name: "New profile".into(),
        ..profiles[1].clone()
    });
    let mut vacant_slots = original_slots;
    vacant_slots[1] = None;
    let snapshot = store
        .patch(patch(serde_json::json!({"profiles":reordered})))
        .unwrap();
    assert_eq!(snapshot.settings.profiles.shortcut_slots, vacant_slots);
    for invalid in [
        vec![Some(profiles[0].id), Some(profiles[0].id)],
        vec![Some(profiles[1].id)],
        vec![None; 7],
    ] {
        let err = store
            .patch(patch(serde_json::json!({"shortcutSlots":invalid})))
            .unwrap_err();
        assert_eq!(err.field.as_deref(), Some("profiles.shortcutSlots"));
        assert_eq!(store.get().unwrap().revision, snapshot.revision);
    }

    vacant_slots[1] = Some(profiles[6].id);
    store
        .patch(patch(serde_json::json!({"shortcutSlots":vacant_slots})))
        .unwrap();
    assert_eq!(
        open().get().unwrap().settings.profiles.shortcut_slots,
        vacant_slots
    );
    let shortened = store
        .patch(patch(serde_json::json!({"shortcutSlots":[]})))
        .unwrap();
    assert_eq!(shortened.settings.profiles.shortcut_slots, [None; 6]);
}

#[test]
fn invalid_profile_patches_leave_settings_untouched() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let account_id = Uuid::new_v4();
    let profile = MailProfile {
        id: Uuid::new_v4(),
        name: "Work".into(),
        color: "#2563eb".into(),
        account_ids: vec![account_id],
        default_sender_account_id: None,
    };
    let revision = store.get().unwrap().revision;
    for (profiles, field) in [
        (
            vec![MailProfile {
                name: " ".into(),
                ..profile.clone()
            }],
            "profiles.name",
        ),
        (
            vec![MailProfile {
                name: "all accounts".into(),
                ..profile.clone()
            }],
            "profiles.name",
        ),
        (
            vec![
                profile.clone(),
                MailProfile {
                    id: Uuid::new_v4(),
                    name: "WORK".into(),
                    ..profile.clone()
                },
            ],
            "profiles.name",
        ),
        (
            vec![
                profile.clone(),
                MailProfile {
                    name: "Other".into(),
                    ..profile.clone()
                },
            ],
            "profiles.id",
        ),
        (
            vec![MailProfile {
                color: "currentColor".into(),
                ..profile.clone()
            }],
            "profiles.color",
        ),
        (
            vec![MailProfile {
                account_ids: vec![],
                ..profile.clone()
            }],
            "profiles.accountIds",
        ),
        (
            vec![MailProfile {
                default_sender_account_id: Some(Uuid::new_v4()),
                ..profile.clone()
            }],
            "profiles.defaultSenderAccountId",
        ),
    ] {
        let error = store
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(profiles),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some(field));
    }
    let snapshot = store.get().unwrap();
    assert_eq!(snapshot.revision, revision);
    assert!(!snapshot.stored);
    assert_eq!(snapshot.settings.profiles, ProfilesSettings::default());
}

#[test]
fn malformed_saved_profiles_preserve_unrelated_preferences() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"profiles":{"profiles":false},"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(snapshot.settings.profiles, ProfilesSettings::default());
    assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
    assert!(!snapshot.recovered);
}

#[test]
fn language_selection_resolves_with_the_host_and_preserves_old_files() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open_with_locale(directory.path(), SupportedLocale::En).unwrap();
    let fresh = store.get().unwrap();
    assert_eq!(fresh.settings.general.language, "system");
    assert_eq!(fresh.effective_locale, SupportedLocale::En);
    assert_eq!(fresh.revision, 0);
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open_with_locale(directory.path(), SupportedLocale::En)
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(legacy.settings.general.language, "zh-CN");
    assert_eq!(legacy.effective_locale, SupportedLocale::ZhCn);
    assert_eq!(legacy.settings.appearance.theme, ThemeMode::Dark);
    assert!(!legacy.recovered);
}

#[test]
fn invalid_saved_language_recovers_only_that_field() {
    for invalid in [
        serde_json::json!("fr"),
        serde_json::json!(17),
        serde_json::Value::Null,
    ] {
        let directory = TempDir::new().unwrap();
        let value = serde_json::json!({"version":1,"settings":{"general":{"language":invalid},"appearance":{"theme":"dark"}}});
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let snapshot = SettingsStore::open_with_locale(directory.path(), SupportedLocale::ZhCn)
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(snapshot.settings.general.language, "system");
        assert_eq!(snapshot.effective_locale, SupportedLocale::ZhCn);
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);
    }
}

#[test]
fn malformed_ipc_language_reports_the_specific_field() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    for invalid in [
        serde_json::json!("fr"),
        serde_json::json!(17),
        serde_json::Value::Null,
    ] {
        let patch: SettingsPatch =
            serde_json::from_value(serde_json::json!({"general":{"language":invalid}})).unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("general.language"));
    }
    assert_eq!(store.get().unwrap().revision, 0);
}

#[test]
fn language_commit_is_versioned_and_invalid_input_leaves_it_untouched() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open_with_locale(directory.path(), SupportedLocale::ZhCn).unwrap();
    let selected = store
        .patch(SettingsPatch {
            general: Some(GeneralSettings {
                language: "en".into(),
                ..GeneralSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(selected.revision, 1);
    assert_eq!(selected.effective_locale, SupportedLocale::En);
    let error = store
        .patch(SettingsPatch {
            general: Some(GeneralSettings {
                language: "xx".into(),
                ..GeneralSettings::default()
            }),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("general.language"));
    assert_eq!(store.get().unwrap(), selected);
    let edited = store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                theme: ThemeMode::Dark,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(edited.revision, 2);
    assert_eq!(edited.settings.general.language, "en");
    let persisted: serde_json::Value =
        serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
    assert!(persisted.get("revision").is_none());
    assert!(persisted.get("effectiveLocale").is_none());
    assert_eq!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .revision,
        0
    );

    for (code, expected) in [
        ("zh-TW", SupportedLocale::ZhTw),
        ("ja", SupportedLocale::Ja),
    ] {
        let updated = store
            .patch(SettingsPatch {
                general: Some(GeneralSettings {
                    language: code.into(),
                    ..GeneralSettings::default()
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.settings.general.language, code);
        assert_eq!(updated.effective_locale, expected);
    }
}

#[test]
fn failed_disk_commit_does_not_publish_a_new_language_or_revision() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open_with_locale(directory.path(), SupportedLocale::ZhCn).unwrap();
    let before = store.get().unwrap();
    fs::create_dir(directory.path().join(SETTINGS_FILE_NAME)).unwrap();
    assert!(
        store
            .patch(SettingsPatch {
                general: Some(GeneralSettings {
                    language: "en".into(),
                    ..GeneralSettings::default()
                }),
                ..Default::default()
            })
            .is_err()
    );
    assert_eq!(store.get().unwrap(), before);
}

#[test]
fn update_persists_readable_json_that_reloads() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let mut settings = appearance("#3B82F6", "Inter, 'PingFang SC'");
    settings.appearance.theme = ThemeMode::Dark;
    settings.appearance.interface_font_size = 18;
    settings.appearance.mail_font_size = 16;

    let snapshot = store.update(settings).unwrap();
    assert!(snapshot.stored);
    assert_eq!(snapshot.settings.appearance.accent_color, "#3b82f6");
    assert_eq!(
        snapshot.settings.appearance.interface_font,
        "Inter, PingFang SC"
    );

    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"version\": 1"));
    assert!(text.contains("\"theme\": \"dark\""));
    assert!(text.ends_with('\n'));
    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(reloaded.settings, snapshot.settings);
    assert!(reloaded.stored);
    // No temporary file is left behind.
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn update_creates_a_missing_data_directory() {
    let directory = TempDir::new().unwrap();
    let nested = directory.path().join("not-yet-created");
    let store = SettingsStore::open(&nested).unwrap();

    store.update(AppSettings::default()).unwrap();
    assert!(nested.join(SETTINGS_FILE_NAME).is_file());
}

#[test]
fn font_families_are_split_trimmed_and_unquoted_in_order() {
    for (input, expected) in [
        ("", ""),
        ("   ", ""),
        (" , ,", ""),
        ("Inter", "Inter"),
        (
            " \"SF Pro Text\" ,  'PingFang SC',, system-ui ",
            "SF Pro Text, PingFang SC, system-ui",
        ),
        ("思源黑体, sans-serif", "思源黑体, sans-serif"),
    ] {
        assert_eq!(
            normalize_font_families(input).as_deref(),
            Some(expected),
            "{input:?}"
        );
    }
}

#[test]
fn font_families_that_could_escape_css_are_rejected() {
    let too_many = vec!["A"; MAX_FONT_FAMILIES + 1].join(",");
    let too_long = "A".repeat(MAX_FONT_FAMILY_CHARS + 1);
    for input in [
        "Inter\"; color: red",
        "a}body{display:none",
        "url(x)",
        "back\\slash",
        "line\nbreak",
        "<style>",
        "'unbalanced",
        too_many.as_str(),
        too_long.as_str(),
    ] {
        assert_eq!(normalize_font_families(input), None, "{input:?}");
    }
}

#[test]
fn invalid_updates_are_rejected_with_the_field_and_change_nothing() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    for (settings, field) in [
        (appearance("blue", ""), "appearance.accentColor"),
        (appearance("#12345", ""), "appearance.accentColor"),
        (appearance("", "Inter; x"), "appearance.interfaceFont"),
    ] {
        let error = store.update(settings).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some(field));
    }
    assert!(!store.get().unwrap().stored);
    assert!(!directory.path().join(SETTINGS_FILE_NAME).exists());
}

#[test]
fn unreadable_files_are_moved_aside_and_defaults_are_used() {
    for content in [
        "{ not json",
        r#"{"version": 99, "settings": {}}"#,
        r#"{"settings": {}}"#,
        r#"{"version": 1, "settings": {"appearance": {"theme": "sepia"}}}"#,
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME), content).unwrap();

        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert_eq!(snapshot.settings, AppSettings::default(), "{content}");
        assert!(snapshot.recovered);
        assert!(!snapshot.stored);
        assert_eq!(file_text(&directory, BACKUP_FILE_NAME), content);
        assert!(!directory.path().join(SETTINGS_FILE_NAME).exists());

        // The next save starts a clean file and clears the notice.
        let saved = store.update(AppSettings::default()).unwrap();
        assert!(!saved.recovered);
        assert_eq!(file_text(&directory, BACKUP_FILE_NAME), content);
    }
}

#[test]
fn hand_edited_files_keep_valid_fields_and_reset_invalid_strings() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r##"{
  "version": 1,
  "settings": {
    "appearance": {
      "theme": "light",
      "accentColor": "#GGGGGG",
      "interfaceFont": "  'Noto Sans SC' , serif",
      "futureOption": true
    },
    "futureGroup": {}
  }
}"##,
    )
    .unwrap();

    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!snapshot.recovered);
    let appearance = snapshot.settings.appearance;
    assert_eq!(appearance.theme, ThemeMode::Light);
    assert_eq!(appearance.accent_color, "");
    assert_eq!(appearance.interface_font, "Noto Sans SC, serif");
    assert_eq!(appearance.interface_font_size, INTERFACE_FONT_SIZE_DEFAULT);
    assert_eq!(appearance.mail_font_size, MAIL_FONT_SIZE_DEFAULT);
    // Settings saved before the option existed get the one-line default.
    assert_eq!(appearance.list_density, ListDensity::Default);
    assert!(!appearance.list_dividers);
    assert_eq!(appearance.preview_lines, PreviewLines::One);
    assert_eq!(appearance.mailbox_label, MailboxLabel::Name);
}

#[test]
fn list_density_persists_and_a_document_without_it_loads_as_default() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                list_density: ListDensity::Compact,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"listDensity\": \"compact\""));
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored.settings.appearance.list_density,
        ListDensity::Compact
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!legacy.recovered);
    assert_eq!(legacy.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        legacy.settings.appearance.list_density,
        ListDensity::Default
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","listDensity":"invalid"}}}"#,
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!repaired.recovered);
    assert_eq!(repaired.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        repaired.settings.appearance.list_density,
        ListDensity::Default
    );
}

#[test]
fn list_dividers_default_off_persist_and_recover_invalid_values() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert!(!store.get().unwrap().settings.appearance.list_dividers);

    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                list_dividers: true,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"listDividers\": true"));
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(restored.settings.appearance.list_dividers);

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!legacy.recovered);
    assert_eq!(legacy.settings.appearance.theme, ThemeMode::Dark);
    assert!(!legacy.settings.appearance.list_dividers);

    for invalid in [r#""invalid""#, "null"] {
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(r#"{{"version":1,"settings":{{"appearance":{{"theme":"dark","listDividers":{invalid}}}}}}}"#),
        )
        .unwrap();
        let repaired = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!repaired.recovered);
        assert_eq!(repaired.settings.appearance.theme, ThemeMode::Dark);
        assert!(!repaired.settings.appearance.list_dividers);
    }
}

#[test]
fn mailbox_label_persists_and_a_document_without_it_loads_as_name() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                mailbox_label: MailboxLabel::Icon,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"mailboxLabel\": \"icon\""));
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored.settings.appearance.mailbox_label,
        MailboxLabel::Icon
    );

    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                mailbox_label: MailboxLabel::Bar,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let bar_text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(bar_text.contains("\"mailboxLabel\": \"bar\""));
    let restored_bar = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored_bar.settings.appearance.mailbox_label,
        MailboxLabel::Bar
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{ "appearance": { "theme": "dark" } }"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(legacy.settings.appearance.mailbox_label, MailboxLabel::Name);
}

#[test]
fn date_grouping_defaults_and_persists_appearance_choices() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let mut appearance = store.get().unwrap().settings.appearance;
    assert!(appearance.group_by_date);
    assert_eq!(appearance.week_starts_on, WeekStartsOn::Monday);

    appearance.group_by_date = false;
    appearance.week_starts_on = WeekStartsOn::Sunday;
    store
        .patch(SettingsPatch {
            appearance: Some(appearance.clone()),
            ..Default::default()
        })
        .unwrap();
    let saved = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(saved.settings.appearance, appearance);

    fs::write(
        &path,
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","groupByDate":null,"weekStartsOn":"invalid"}}}"#,
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(repaired.settings.appearance.theme, ThemeMode::Dark);
    assert!(repaired.settings.appearance.group_by_date);
    assert_eq!(
        repaired.settings.appearance.week_starts_on,
        WeekStartsOn::Monday
    );
}

#[test]
fn snapshot_serializes_as_camel_case_for_the_frontend() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let value = serde_json::to_value(store.get().unwrap()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "settings": {
                "ai": { "connections": [], "defaultModel": null, "translationModel": null, "route": { "kind": "inherit" } },
                "general": { "language": "system", "autoUpdate": true, "updateSource": "github", "closeBehavior": "ask", "releaseUiInBackground": false, "showMenuBarIcon": true, "showMenuBarUnreadCount": true, "hideDockInBackground": false, "silentStart": false, "singleKeyShortcuts": true, "startupView": "now", "downloadDirectory": null, "askDownloadLocation": true },
                "network": { "route": { "kind": "system" } },
                "mail": { "offlineWindow": "off", "autoCopyVerificationCodes": false, "markVerificationMailReadAfterCopy": false, "trashVerificationMailAfterCopy": false, "syncWindow": "days30", "syncInterval": "minute1", "detectActionItems": true, "quickReplyBar": true, "swipeLeft": "archive", "swipeRight": "read", "autoMarkAsRead": true, "autoMarkAsReadDelaySeconds": 0, "markReadOnArchiveOrDelete": false, "inboxView": "focused", "unreadCountsMainListOnly": false, "subjectChangeThreading": "keep", "conversationDeleteSent": "ask", "resurfaceOverdueWatchInInbox": true, "autoGroupSenders": false, "archiveMode": "local", "accountArchiveModes": {} },
                "appearance": {
                    "theme": "system",
                    "appIcon": "dark",
                    "windowTranslucency": true,
                    "accentColor": "",
                    "interfaceFont": "",
                    "mailFont": "",
                    "mailTheme": "follow",
                    "interfaceFontSize": 16,
                    "mailFontSize": 14,
                    "attachmentDisplay": "full",
                    "attachmentPosition": "bottom",
                    "listDensity": "default",
                    "listDividers": false,
                    "showOfflineMarker": true,
                    "previewLines": "one",
                    "mailboxLabel": "name",
                    "tagIndicator": "dotAndName",
                    "conversationMode": "listAndReader",
                    "threadOrder": "oldestFirst",
                    "threadExpand": "all",
                    "collapseLongThreads": true,
                    "foldQuotedReplies": "always",
                    "groupByDate": true,
                    "weekStartsOn": "monday",
                    "sidebarMotion": "full",
                    "sidebarFolderStyle": "standard"
                },
                "security": { "remoteImages": "ask", "senderAvatars": true, "trustedImageSenders": [], "trustedImageDomains": [] },
                "layout": { "navWidth": 256, "navCollapsed": false, "listWidth": 420, "readerCollapsed": false, "readingMode": "split", "assistantWidth": 380, "contactsListWidth": 320, "contextInspectorOpen": false, "accountOrder": [], "sidebar": { "header": [], "main": [], "more": [], "hidden": [] } },
                "notifications": {
                    "enabled": true,
                    "showPreview": true,
                    "whenFocused": false,
                    "sound": "system",
                    "mutedAccounts": [],
                    "mutedSenders": [],
                    "trayFlash": false,
                    "priorityOnly": false,
                    "scope": "all",
                    "actions": ["star", "read", "archive"],
                    "remindersEnabled": true,
                    "remindersInAppBanner": true,
                    "remindersTrayFlash": true
                },
                "badge": { "enabled": true, "excludedAccounts": [], "includeReminders": true },
                "now": { "arrangement": "auto", "order": [], "hidden": [], "ambientMode": "full" },
                "profiles": { "profiles": [], "activeProfileId": null, "shortcutSlots": [] },
                "compose": { "defaultAccountId": "", "undoSendSeconds": 0, "openMode": "window", "autoSaveContacts": false, "autoSaveContactsPromptDismissed": false, "collapseHeader": true, "signatureDivider": true },
                "mcp": { "enabled": false, "allowTrash": false, "readHtml": false, "maxConnections": 32, "excludedAccounts": [] },
                "assistant": {
                    "enabled": true,
                    "model": null,
                    "consented": null,
                    "excludedAccounts": [],
                    "organize": "direct",
                    "aiDrafts": "direct",
                    "send": "confirm",
                    "instructions": "",
                    "saveHistory": true,
                    "readHtml": false,
                    "summary": {
                        "auto": false,
                        "senders": [],
                        "style": "brief",
                        "language": { "mode": "interface" },
                        "collapsed": false
                    },
                    "actionItems": {
                        "autoExtract": false,
                        "promptDismissed": false
                    }
                },
                "translation": {
                    "provider": "microsoftFree",
                    "microsoftRegion": "",
                    "route": { "kind": "inherit" },
                    "targetLanguage": "auto",
                    "suggest": true,
                    "neverSuggest": [],
                    "alwaysTranslate": [],
                    "includeQuotes": false,
                    "comparisonLayout": "inline",
                    "comparisonStyle": "quote",
                    "consentedProvider": null,
                    "consentedAi": null
                }
            },
            "stored": false,
            "recovered": false,
            "effectiveLocale": "en",
            "revision": 0
        })
    );
}

#[test]
fn conversation_delete_sent_policy_persists_validates_and_repairs() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.mail.conversation_delete_sent,
        ConversationDeleteSentPolicy::Ask
    );

    for policy in [
        ConversationDeleteSentPolicy::KeepSent,
        ConversationDeleteSentPolicy::IncludeSent,
        ConversationDeleteSentPolicy::Ask,
    ] {
        let mut mail = store.get().unwrap().settings.mail;
        mail.conversation_delete_sent = policy;
        let updated = store
            .patch(SettingsPatch {
                mail: Some(mail),
                ..SettingsPatch::default()
            })
            .unwrap();
        assert_eq!(updated.settings.mail.conversation_delete_sent, policy);
    }

    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"mail":{"conversationDeleteSent":"alwaysDeleteEverything"}}"#)
            .unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("mail.conversationDeleteSent"));

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"mail":{"conversationDeleteSent":"bogus"}}}"#,
    )
    .unwrap();
    let reopened = SettingsStore::open(directory.path()).unwrap();
    let snapshot = reopened.get().unwrap();
    assert_eq!(
        snapshot.settings.mail.conversation_delete_sent,
        ConversationDeleteSentPolicy::Ask
    );
}

#[test]
fn older_settings_default_to_ask_and_section_patches_preserve_other_settings() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.security.remote_images,
        RemoteImagePolicy::Ask
    );
    assert!(store.get().unwrap().settings.security.sender_avatars);
    store
        .patch(SettingsPatch {
            security: Some(SecuritySettings {
                remote_images: RemoteImagePolicy::Automatic,
                sender_avatars: false,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                interface_font_size: 18,
                mail_font_size: 16,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored.settings.security.remote_images,
        RemoteImagePolicy::Automatic
    );
    assert!(!restored.settings.security.sender_avatars);
    assert_eq!(restored.settings.appearance.interface_font_size, 18);
    assert_eq!(restored.settings.appearance.mail_font_size, 16);
}

#[test]
fn contacts_layout_fields_validate_patch_and_clamp_on_load() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    // Out-of-range contacts_list_width is rejected on explicit patch.
    let err = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                contacts_list_width: Some(100),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);

    // Valid patch updates both contacts_list_width and context_inspector_open while preserving other fields.
    let updated = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                contacts_list_width: Some(420),
                context_inspector_open: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(updated.settings.layout.contacts_list_width, 420);
    assert!(updated.settings.layout.context_inspector_open);
    assert_eq!(updated.settings.layout.list_width, 420);

    // Corrupted on-disk value is clamped cleanly to [CONTACTS_LIST_WIDTH_MIN, CONTACTS_LIST_WIDTH_MAX].
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"layout":{"contactsListWidth":9999,"contextInspectorOpen":true}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        sanitized.settings.layout.contacts_list_width,
        CONTACTS_LIST_WIDTH_MAX
    );
    assert!(sanitized.settings.layout.context_inspector_open);
}

#[test]
fn font_sizes_are_bounded_independently_and_migrate_legacy_presets() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    for (ui, mail, field) in [
        (13, 14, "appearance.interfaceFontSize"),
        (21, 14, "appearance.interfaceFontSize"),
        (16, 11, "appearance.mailFontSize"),
        (16, 21, "appearance.mailFontSize"),
    ] {
        let err = store
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    interface_font_size: ui,
                    mail_font_size: mail,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some(field));
    }

    // Legacy `fontSize` presets map to their exact historical pixel sizes.
    for (preset, expected_ui, expected_mail) in
        [("small", 15, 13), ("default", 16, 14), ("large", 17, 16)]
    {
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(
                r#"{{"version": 1, "settings": {{"appearance": {{"fontSize": "{preset}"}}}}}}"#
            ),
        )
        .unwrap();
        let snap = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snap.recovered);
        assert_eq!(snap.settings.appearance.interface_font_size, expected_ui);
        assert_eq!(snap.settings.appearance.mail_font_size, expected_mail);
    }

    // Hand-edited out-of-range integers clamp into bounds; wrong types fall back to defaults without `.bak`.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version": 1, "settings": {"appearance": {"interfaceFontSize": 99, "mailFontSize": 6}}}"#,
    )
    .unwrap();
    let clamped = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!clamped.recovered);
    assert_eq!(
        clamped.settings.appearance.interface_font_size,
        INTERFACE_FONT_SIZE_MAX
    );
    assert_eq!(
        clamped.settings.appearance.mail_font_size,
        MAIL_FONT_SIZE_MIN
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version": 1, "settings": {"appearance": {"interfaceFontSize": "huge", "mailFontSize": -2}}}"#,
    )
    .unwrap();
    let recovered_fields = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!recovered_fields.recovered);
    assert_eq!(
        recovered_fields.settings.appearance.interface_font_size,
        INTERFACE_FONT_SIZE_DEFAULT
    );
    assert_eq!(
        recovered_fields.settings.appearance.mail_font_size,
        MAIL_FONT_SIZE_DEFAULT
    );
}

#[test]
fn mail_body_css_uses_defaults_user_fonts_and_font_size() {
    let default = mail_body_css(&AppearanceSettings::default());
    assert!(default.contains("font-family:-apple-system"), "{default}");
    assert!(default.contains("font-size:14px"));
    assert!(default.contains("-webkit-font-smoothing:antialiased"));
    assert!(default.contains("-moz-osx-font-smoothing:grayscale"));
    assert!(default.contains("overflow-wrap:break-word"));
    assert!(default.contains(".mailx-page{display:flow-root;"));
    assert!(default.contains(".mailx-body{display:flow-root;"));
    assert!(!default.contains("anywhere"));
    assert!(default.contains(".mailx-blocked-pixel{display:none!important}"));
    assert!(default.contains(".mailx-blocked-spacer{"));
    assert!(default.contains(".mailx-blocked-image{"));
    assert!(default.contains(".mailx-blocked-image>.mailx-blocked-image__icon{"));
    assert!(default.contains(".mailx-blocked-image>.mailx-blocked-image__alt{"));
    // The notice of an oversized image shares the look; its rules come later so
    // that its longer text may wrap.
    let shared = default.find(".mailx-blocked-image--tall>.mailx-blocked-image__alt");
    let notice = default.find(".mailx-oversized-image>.mailx-blocked-image__alt{");
    assert!(shared.is_some() && shared < notice, "{default}");
    assert!(default.contains(".mailx-oversized-image[role=button]:focus-visible{outline:"));

    let custom = mail_body_css(&AppearanceSettings {
        mail_font: "LXGW WenKai, Georgia".into(),
        mail_font_size: 16,
        ..AppearanceSettings::default()
    });
    assert!(
        custom.contains("font-family:\"LXGW WenKai\", \"Georgia\", sans-serif;font-size:16px"),
        "{custom}"
    );

    let generic = mail_body_css(&AppearanceSettings {
        mail_font: "Georgia, serif".into(),
        ..AppearanceSettings::default()
    });
    assert!(
        generic.contains("font-family:\"Georgia\", serif;"),
        "{generic}"
    );
}

#[test]
fn mail_font_is_validated_like_the_interface_font() {
    let mut settings = AppSettings::default();
    settings.appearance.mail_font = " 'Noto Serif SC' , , Georgia".into();
    assert_eq!(
        settings.clone().normalized().unwrap().appearance.mail_font,
        "Noto Serif SC, Georgia"
    );
    settings.appearance.mail_font = "Bad;Font".into();
    assert!(settings.normalized().is_err());
}

#[test]
fn nav_width_defaults_persists_and_is_validated() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.nav_width, 256);

    let saved = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                nav_width: Some(300),
                ..LayoutSettingsPatch::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(saved.settings.layout.nav_width, 300);
    assert!(file_text(&directory, SETTINGS_FILE_NAME).contains("\"navWidth\": 300"));
    assert_eq!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .layout
            .nav_width,
        300
    );

    for width in [0, 219, 421] {
        let error = store
            .patch(SettingsPatch {
                layout: Some(LayoutSettingsPatch {
                    nav_width: Some(width),
                    ..LayoutSettingsPatch::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("layout.navWidth"));
    }
    assert_eq!(store.get().unwrap().settings.layout.nav_width, 300);
}

#[test]
fn hand_edited_nav_width_is_clamped_on_load() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"layout":{"navWidth":9999}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.nav_width, 420);
}

#[test]
fn notifications_default_on_and_muted_accounts_are_cleaned_or_rejected() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"sound":"chime","mutedAccounts":["b"," a ","b",""]}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let loaded = store.get().unwrap().settings.notifications;
    assert!(loaded.enabled && loaded.show_preview && !loaded.when_focused);
    // Older files have no tray flash: it stays off until asked for.
    assert!(!loaded.tray_flash);
    assert_eq!(loaded.sound, NotificationSound::Chime);
    // A hand-edited list with a blank entry is unusable as a whole: nothing muted.
    assert!(loaded.muted_accounts.is_empty());

    let saved = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                muted_accounts: vec!["b".into(), " a ".into(), "b".into()],
                when_focused: true,
                tray_flash: true,
                ..NotificationSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(saved.settings.notifications.muted_accounts, ["a", "b"]);
    assert!(saved.settings.notifications.when_focused);
    assert!(saved.settings.notifications.tray_flash);

    let error = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                muted_accounts: vec!["bad\nid".into()],
                ..NotificationSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("notifications.mutedAccounts"));
    assert_eq!(
        store.get().unwrap().settings.notifications.muted_accounts,
        ["a", "b"]
    );
}

#[test]
fn muted_senders_default_empty_normalize_reject_invalid_and_repair_on_load() {
    let directory = TempDir::new().unwrap();
    // Legacy file without mutedSenders loads as empty.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":true}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert!(
        store
            .get()
            .unwrap()
            .settings
            .notifications
            .muted_senders
            .is_empty()
    );

    // Hand-edited file keeps valid addresses, drops invalid entries, sorts and deduplicates.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":false,"mutedSenders":[" Bob@Example.com ","not-an-email","alice@example.com","bob@example.com"]}}}"#,
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!repaired.recovered);
    assert!(!repaired.settings.notifications.enabled);
    assert_eq!(
        repaired.settings.notifications.muted_senders,
        ["alice@example.com", "bob@example.com"]
    );

    // Wrong JSON type for mutedSenders drops only that field.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":false,"mutedSenders":[123]}}}"#,
    )
    .unwrap();
    let repaired_type = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!repaired_type.recovered);
    assert!(!repaired_type.settings.notifications.enabled);
    assert!(
        repaired_type
            .settings
            .notifications
            .muted_senders
            .is_empty()
    );

    // IPC patch normalizes valid entries and rejects invalid or oversized lists.
    let saved = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                muted_senders: vec![
                    " Z@example.com ".into(),
                    "a@example.com".into(),
                    "z@example.com".into(),
                ],
                ..NotificationSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(
        saved.settings.notifications.muted_senders,
        ["a@example.com", "z@example.com"]
    );
    assert!(
        saved
            .settings
            .notifications
            .is_sender_muted(" Z@Example.COM ")
    );
    assert!(
        !saved
            .settings
            .notifications
            .is_sender_muted("other@example.com")
    );

    let oversized: Vec<String> = (0..=MAX_MUTED_SENDERS)
        .map(|i| format!("u{i}@example.com"))
        .collect();
    for bad in [
        vec!["not-an-address".into()],
        vec!["a@b@c.com".into()],
        vec!["a b@c.com".into()],
        oversized,
    ] {
        let error = store
            .patch(SettingsPatch {
                notifications: Some(NotificationSettings {
                    muted_senders: bad,
                    ..NotificationSettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("notifications.mutedSenders"));
    }
    assert_eq!(
        store.get().unwrap().settings.notifications.muted_senders,
        ["a@example.com", "z@example.com"]
    );
}

#[test]
fn badge_defaults_on_for_old_files_and_excluded_accounts_are_cleaned_or_rejected() {
    let directory = TempDir::new().unwrap();
    // A file from before the badge setting existed.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":false}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.badge,
        BadgeSettings::default()
    );
    assert!(store.get().unwrap().settings.badge.enabled);

    let saved = store
        .patch(SettingsPatch {
            badge: Some(BadgeSettings {
                enabled: false,
                excluded_accounts: vec!["b".into(), " a ".into(), "b".into()],
                ..BadgeSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert!(!saved.settings.badge.enabled);
    assert_eq!(saved.settings.badge.excluded_accounts, ["a", "b"]);
    // Other sections keep their values.
    assert!(!saved.settings.notifications.enabled);

    let error = store
        .patch(SettingsPatch {
            badge: Some(BadgeSettings {
                excluded_accounts: vec!["".into()],
                ..BadgeSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("badge.excludedAccounts"));
    assert_eq!(
        store.get().unwrap().settings.badge.excluded_accounts,
        ["a", "b"]
    );
}

#[test]
fn malformed_badge_fields_fall_back_alone() {
    for (text, enabled, excluded) in [
        (
            r#"{"version":1,"settings":{"badge":{"enabled":"no","excludedAccounts":["x"]},"layout":{"navWidth":300}}}"#,
            true,
            vec!["x".to_owned()],
        ),
        (
            r#"{"version":1,"settings":{"badge":{"enabled":false,"excludedAccounts":[1]},"layout":{"navWidth":300}}}"#,
            false,
            vec![],
        ),
        (
            r#"{"version":1,"settings":{"badge":true,"layout":{"navWidth":300}}}"#,
            true,
            vec![],
        ),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME), text).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.recovered, "{text}");
        assert_eq!(snapshot.settings.layout.nav_width, 300, "{text}");
        assert_eq!(snapshot.settings.badge.enabled, enabled, "{text}");
        assert_eq!(
            snapshot.settings.badge.excluded_accounts, excluded,
            "{text}"
        );
    }
}

#[test]
fn list_width_defaults_persists_alongside_nav_width_and_is_validated() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.list_width, 420);

    store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                nav_width: Some(280),
                nav_collapsed: Some(true),
                list_width: Some(520),
                reader_collapsed: Some(true),
                ..LayoutSettingsPatch::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .layout;
    assert_eq!((reloaded.nav_width, reloaded.list_width), (280, 520));
    // The folded reader and the sidebar's icon rail are restored too.
    assert!(reloaded.reader_collapsed);
    assert!(reloaded.nav_collapsed);
    assert!(file_text(&directory, SETTINGS_FILE_NAME).contains("\"listWidth\": 520"));

    for width in [0, 299, 2001] {
        let error = store
            .patch(SettingsPatch {
                layout: Some(LayoutSettingsPatch {
                    nav_width: Some(280),
                    list_width: Some(width),
                    reader_collapsed: Some(true),
                    ..LayoutSettingsPatch::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("layout.listWidth"));
    }
    assert_eq!(store.get().unwrap().settings.layout.list_width, 520);
}

#[test]
fn settings_saved_before_the_list_width_existed_get_the_default_and_wild_values_are_clamped() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"layout":{"navWidth":300}}}"#,
    )
    .unwrap();
    let layout = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .layout;
    assert_eq!((layout.nav_width, layout.list_width), (300, 420));
    // Settings from before the options existed start with the reader and the full sidebar shown.
    assert!(!layout.reader_collapsed);
    assert!(!layout.nav_collapsed);
    assert_eq!(layout.reading_mode, ReadingMode::Split);
    assert!(layout.account_order.is_empty());

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"layout":{"listWidth":99999}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.list_width, 2000);
}

#[test]
fn reading_mode_persists_independently_of_the_split_layout() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.layout.reading_mode,
        ReadingMode::Split
    );

    for patch in [
        serde_json::json!({ "layout": { "listWidth": 510, "readerCollapsed": true } }),
        serde_json::json!({ "layout": { "readingMode": "single" } }),
        serde_json::json!({ "layout": { "navWidth": 290 } }),
    ] {
        store.patch(serde_json::from_value(patch).unwrap()).unwrap();
    }

    let layout = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .layout;
    assert_eq!(layout.reading_mode, ReadingMode::Single);
    assert_eq!((layout.nav_width, layout.list_width), (290, 510));
    assert!(layout.reader_collapsed);
}

#[test]
fn invalid_reading_mode_is_rejected_on_update_and_repaired_on_load() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"layout":{"readingMode":"other","listWidth":510}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    assert_eq!(before.settings.layout.reading_mode, ReadingMode::Split);
    assert_eq!(before.settings.layout.list_width, 510);
    assert!(!before.recovered);

    for value in [serde_json::json!("other"), serde_json::json!(null)] {
        let patch = serde_json::from_value(serde_json::json!({
            "layout": { "readingMode": value, "listWidth": 530 }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("layout.readingMode"));
        assert_eq!(store.get().unwrap(), before);
    }
}

#[test]
fn thread_order_persists_and_a_document_without_it_loads_oldest_first() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.appearance.thread_order,
        ThreadOrder::OldestFirst
    );
    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                thread_order: ThreadOrder::NewestFirst,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"threadOrder\": \"newestFirst\""));
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored.settings.appearance.thread_order,
        ThreadOrder::NewestFirst
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!legacy.recovered);
    assert_eq!(legacy.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        legacy.settings.appearance.thread_order,
        ThreadOrder::OldestFirst
    );
}

#[test]
fn invalid_thread_order_is_rejected_on_update_and_repaired_on_load() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"appearance":{"threadOrder":"newest","theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    assert!(!before.recovered);
    assert_eq!(
        before.settings.appearance.thread_order,
        ThreadOrder::OldestFirst
    );
    assert_eq!(before.settings.appearance.theme, ThemeMode::Dark);

    for value in [serde_json::json!("sideways"), serde_json::json!(null)] {
        let patch = serde_json::from_value(serde_json::json!({
            "appearance": { "threadOrder": value, "theme": "dark" }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("appearance.threadOrder"));
        assert_eq!(store.get().unwrap(), before);
    }
}

#[test]
fn thread_expand_and_attachment_position_persist_and_default_on_legacy_documents() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap().settings.appearance;
    assert_eq!(initial.thread_expand, ThreadExpand::All);
    assert_eq!(initial.attachment_position, AttachmentPosition::Bottom);

    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                thread_expand: ThreadExpand::UnreadAndLatest,
                attachment_position: AttachmentPosition::Top,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let text = file_text(&directory, SETTINGS_FILE_NAME);
    assert!(text.contains("\"threadExpand\": \"unreadAndLatest\""));
    assert!(text.contains("\"attachmentPosition\": \"top\""));

    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        restored.settings.appearance.thread_expand,
        ThreadExpand::UnreadAndLatest
    );
    assert_eq!(
        restored.settings.appearance.attachment_position,
        AttachmentPosition::Top
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!legacy.recovered);
    assert_eq!(legacy.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(legacy.settings.appearance.thread_expand, ThreadExpand::All);
    assert_eq!(
        legacy.settings.appearance.attachment_position,
        AttachmentPosition::Bottom
    );
}

#[test]
fn invalid_thread_expand_and_attachment_position_are_rejected_and_repaired() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"appearance":{"threadExpand":"latestOnly","attachmentPosition":"middle","theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    assert!(!before.recovered);
    assert_eq!(before.settings.appearance.thread_expand, ThreadExpand::All);
    assert_eq!(
        before.settings.appearance.attachment_position,
        AttachmentPosition::Bottom
    );
    assert_eq!(before.settings.appearance.theme, ThemeMode::Dark);

    for value in [serde_json::json!("none"), serde_json::json!(null)] {
        let patch = serde_json::from_value(serde_json::json!({
            "appearance": { "threadExpand": value, "theme": "dark" }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("appearance.threadExpand"));
        assert_eq!(store.get().unwrap(), before);
    }

    for value in [serde_json::json!("side"), serde_json::json!(null)] {
        let patch = serde_json::from_value(serde_json::json!({
            "appearance": { "attachmentPosition": value, "theme": "dark" }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(
            error.field.as_deref(),
            Some("appearance.attachmentPosition")
        );
        assert_eq!(store.get().unwrap(), before);
    }
}

#[test]
fn account_order_persists_canonical_ids_without_sorting() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let first = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    let second = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let patch = serde_json::from_value(serde_json::json!({
        "layout": { "accountOrder": [format!("  {}  ", first.to_uppercase()), second, first] }
    }))
    .unwrap();
    let saved = store.patch(patch).unwrap();
    assert_eq!(saved.settings.layout.account_order, [first, second]);
    assert_eq!(saved.settings.layout.nav_width, NAV_WIDTH_DEFAULT);
    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(reloaded.settings, saved.settings);
    assert!(file_text(&directory, SETTINGS_FILE_NAME).contains("\"accountOrder\": ["));

    // An empty array intentionally restores the underlying account-list order.
    let cleared = store
        .patch(
            serde_json::from_value(serde_json::json!({ "layout": { "accountOrder": [] } }))
                .unwrap(),
        )
        .unwrap();
    assert!(cleared.settings.layout.account_order.is_empty());
}

#[test]
fn invalid_account_order_reports_its_field_without_changing_settings_or_disk() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let before = store
        .patch(
            serde_json::from_value(serde_json::json!({ "layout": { "accountOrder": [id] } }))
                .unwrap(),
        )
        .unwrap();
    let before_text = file_text(&directory, SETTINGS_FILE_NAME);
    for invalid in [
        serde_json::json!(["not-a-uuid"]),
        serde_json::json!(["  "]),
        serde_json::json!([id, 17]),
        serde_json::json!("not-an-array"),
        serde_json::json!({}),
        serde_json::Value::Null,
        serde_json::json!(vec![id; MAX_ACCOUNT_ORDER + 1]),
    ] {
        let patch = serde_json::from_value(serde_json::json!({
            "layout": { "accountOrder": invalid, "navWidth": 300 }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("layout.accountOrder"));
        assert_eq!(store.get().unwrap(), before);
        assert_eq!(file_text(&directory, SETTINGS_FILE_NAME), before_text);
    }
}

#[test]
fn malformed_saved_account_order_recovers_only_that_field() {
    for invalid in [
        serde_json::json!(["invalid"]),
        serde_json::json!(17),
        serde_json::json!(["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", 17]),
        serde_json::Value::Null,
        serde_json::json!(vec![
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
            MAX_ACCOUNT_ORDER + 1
        ]),
    ] {
        let directory = TempDir::new().unwrap();
        let value = serde_json::json!({
            "version": 1,
            "settings": {
                "layout": { "navWidth": 300, "listWidth": 530, "readerCollapsed": true, "accountOrder": invalid },
                "appearance": { "theme": "dark" }
            }
        });
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.recovered);
        assert!(snapshot.stored);
        assert!(snapshot.settings.layout.account_order.is_empty());
        assert_eq!(snapshot.settings.layout.nav_width, 300);
        assert_eq!(snapshot.settings.layout.list_width, 530);
        assert!(snapshot.settings.layout.reader_collapsed);
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
    }
}

#[test]
fn maximum_account_order_fits_the_settings_file_and_reloads() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let ids: Vec<String> = (0..MAX_ACCOUNT_ORDER)
        .map(|_| Uuid::new_v4().to_string())
        .collect();
    let saved = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                account_order: Some(ids.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(saved.settings.layout.account_order, ids);
    assert!((file_text(&directory, SETTINGS_FILE_NAME).len() as u64) < MAX_FILE_BYTES);
    assert_eq!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings,
        saved.settings
    );
}

#[test]
fn concurrent_layout_fields_merge_and_full_layout_input_still_works() {
    use std::sync::{Arc, Barrier};

    let directory = TempDir::new().unwrap();
    let store = Arc::new(SettingsStore::open(directory.path()).unwrap());
    let barrier = Arc::new(Barrier::new(2));
    let id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    std::thread::scope(|scope| {
        let widths_store = Arc::clone(&store);
        let widths_barrier = Arc::clone(&barrier);
        scope.spawn(move || {
            widths_barrier.wait();
            widths_store
                .patch(
                    serde_json::from_value(serde_json::json!({
                        "layout": { "navWidth": 300, "listWidth": 530, "readerCollapsed": true }
                    }))
                    .unwrap(),
                )
                .unwrap();
        });
        barrier.wait();
        store
            .patch(
                serde_json::from_value(serde_json::json!({
                    "layout": { "accountOrder": [id] }
                }))
                .unwrap(),
            )
            .unwrap();
    });
    let merged = store.get().unwrap();
    assert_eq!(merged.revision, 2);
    assert_eq!(merged.settings.layout.nav_width, 300);
    assert_eq!(merged.settings.layout.list_width, 530);
    assert!(merged.settings.layout.reader_collapsed);
    assert_eq!(merged.settings.layout.account_order, [id]);

    let full = LayoutSettings {
        nav_width: 280,
        list_width: 600,
        ..Default::default()
    };
    let replaced = store
        .patch(SettingsPatch {
            layout: Some(full.clone().into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(replaced.settings.layout, full);
}

#[test]
fn failed_disk_commit_does_not_publish_account_order_or_other_layout_fields() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    fs::create_dir(directory.path().join(SETTINGS_FILE_NAME)).unwrap();
    let patch = serde_json::from_value(serde_json::json!({
        "layout": { "accountOrder": ["aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"], "navWidth": 300 }
    }))
    .unwrap();
    assert!(store.patch(patch).is_err());
    assert_eq!(store.get().unwrap(), before);
}

#[test]
fn compose_defaults_apply_to_old_files_and_patches_keep_other_sections() {
    let directory = TempDir::new().unwrap();
    assert_eq!(
        ComposeSettings::default(),
        ComposeSettings {
            default_account_id: String::new(),
            undo_send_seconds: 0,
            open_mode: ComposeOpenMode::Window,
            auto_save_contacts: false,
            auto_save_contacts_prompt_dismissed: false,
            collapse_header: true,
            signature_divider: true,
        }
    );
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.compose,
        ComposeSettings::default()
    );
    assert!(store.get().unwrap().settings.compose.collapse_header);
    assert!(store.get().unwrap().settings.compose.signature_divider);

    let compose = ComposeSettings {
        default_account_id: "  account-1 ".into(),
        undo_send_seconds: 20,
        open_mode: ComposeOpenMode::Inline,
        collapse_header: false,
        signature_divider: false,
        ..ComposeSettings::default()
    };
    let saved = store
        .patch(SettingsPatch {
            compose: Some(compose),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(saved.settings.compose.default_account_id, "account-1");
    assert_eq!(saved.settings.compose.undo_send_seconds, 20);
    assert_eq!(saved.settings.compose.open_mode, ComposeOpenMode::Inline);
    assert!(!saved.settings.compose.collapse_header);
    assert!(!saved.settings.compose.signature_divider);
    assert_eq!(saved.settings.appearance.theme, ThemeMode::Dark);

    store
        .patch(SettingsPatch {
            layout: Some(LayoutSettings::default().into()),
            ..Default::default()
        })
        .unwrap();
    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(reloaded.settings.compose.undo_send_seconds, 20);
    assert_eq!(reloaded.settings.compose.default_account_id, "account-1");
    assert_eq!(reloaded.settings.compose.open_mode, ComposeOpenMode::Inline);
    assert!(!reloaded.settings.compose.collapse_header);
    assert!(!reloaded.settings.compose.signature_divider);
    let persisted: serde_json::Value =
        serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
    assert_eq!(persisted["settings"]["compose"]["openMode"], "inline");
    assert_eq!(persisted["settings"]["compose"]["collapseHeader"], false);
    assert_eq!(persisted["settings"]["compose"]["signatureDivider"], false);

    let floating = ComposeSettings {
        default_account_id: "account-1".into(),
        undo_send_seconds: 20,
        open_mode: ComposeOpenMode::Floating,
        ..ComposeSettings::default()
    };
    let saved = store
        .patch(SettingsPatch {
            compose: Some(floating),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(saved.settings.compose.open_mode, ComposeOpenMode::Floating);
    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        reloaded.settings.compose.open_mode,
        ComposeOpenMode::Floating
    );
    let persisted: serde_json::Value =
        serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
    assert_eq!(persisted["settings"]["compose"]["openMode"], "floating");
}

#[test]
fn invalid_compose_patches_are_rejected_and_change_nothing() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    for seconds in [1, 4, 6, 15, 31, 45, 90, 301, u32::MAX] {
        let error = store
            .patch(SettingsPatch {
                compose: Some(ComposeSettings {
                    undo_send_seconds: seconds,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("compose.undoSendSeconds"));
    }
    for seconds in UNDO_SEND_SECONDS {
        store
            .patch(SettingsPatch {
                compose: Some(ComposeSettings {
                    undo_send_seconds: seconds,
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
    }
    let error = store
        .patch(SettingsPatch {
            compose: Some(ComposeSettings {
                default_account_id: "a\nb".into(),
                undo_send_seconds: 5,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("compose.defaultAccountId"));
    assert_eq!(UNDO_SEND_SECONDS, [0, 5, 10, 20, 30, 60]);
    assert_eq!(
        store.get().unwrap().settings.compose.undo_send_seconds,
        UNDO_SEND_SECONDS[5]
    );
}

#[test]
fn hand_edited_invalid_compose_values_fall_back_to_defaults() {
    for seconds in [7, 45, 90, 301] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(
                r#"{{"version":1,"settings":{{"compose":{{"defaultAccountId":"keep-me","undoSendSeconds":{seconds}}}}}}}"#
            ),
        )
        .unwrap();
        let compose = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .compose;
        assert_eq!(compose.undo_send_seconds, 0);
        assert_eq!(compose.default_account_id, "keep-me");
    }
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"compose":{"defaultAccountId":"keep-me","undoSendSeconds":60}}}"#,
    )
    .unwrap();
    let compose = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .compose;
    assert_eq!(compose.undo_send_seconds, 60);
    assert_eq!(compose.default_account_id, "keep-me");
}

#[test]
fn hand_edited_non_boolean_collapse_header_falls_back_to_the_default() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"compose":{"defaultAccountId":"keep-me","collapseHeader":"no"}}}"#,
    )
    .unwrap();
    let compose = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .compose;
    assert!(compose.collapse_header);
    assert_eq!(compose.default_account_id, "keep-me");
}

#[test]
fn hand_edited_non_boolean_signature_divider_falls_back_to_the_default() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"compose":{"defaultAccountId":"keep-me","signatureDivider":"no"}}}"#,
    )
    .unwrap();
    let compose = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .compose;
    assert!(compose.signature_divider);
    assert_eq!(compose.default_account_id, "keep-me");
}

#[test]
fn compose_open_mode_rejects_unknown_input_and_repairs_hand_edited_files() {
    // Client input: only the three modes, reported as `compose.openMode`.
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    for value in [
        serde_json::json!("tab"),
        serde_json::json!("Window"),
        serde_json::json!("Floating"),
        serde_json::json!(""),
        serde_json::json!(1),
        serde_json::json!(null),
    ] {
        let patch: SettingsPatch = serde_json::from_value(serde_json::json!({
            "compose": { "defaultAccountId": "", "undoSendSeconds": 0, "openMode": value }
        }))
        .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation, "{value}");
        assert_eq!(error.field.as_deref(), Some("compose.openMode"), "{value}");
    }
    assert_eq!(
        store.get().unwrap().settings.compose.open_mode,
        ComposeOpenMode::Window
    );
    // A patch without the field means the default.
    let patch: SettingsPatch = serde_json::from_value(serde_json::json!({
        "compose": { "defaultAccountId": "", "undoSendSeconds": 0 }
    }))
    .unwrap();
    assert_eq!(
        store.patch(patch).unwrap().settings.compose.open_mode,
        ComposeOpenMode::Window
    );
    // Stored files: unknown values fall back to a window, the rest is kept.
    for (value, expected) in [
        (serde_json::json!("inline"), ComposeOpenMode::Inline),
        (serde_json::json!("floating"), ComposeOpenMode::Floating),
        (serde_json::json!("window"), ComposeOpenMode::Window),
        (serde_json::json!("sheet"), ComposeOpenMode::Window),
        (serde_json::json!(7), ComposeOpenMode::Window),
        (serde_json::json!({"x": 1}), ComposeOpenMode::Window),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version": 1, "settings": {
                "compose": {"defaultAccountId": "keep-me", "undoSendSeconds": 10, "openMode": value},
                "appearance": {"theme": "dark"}
            }})
            .to_string(),
        )
        .unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(snapshot.settings.compose.open_mode, expected, "{value}");
        assert_eq!(snapshot.settings.compose.default_account_id, "keep-me");
        assert_eq!(snapshot.settings.compose.undo_send_seconds, 10);
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);
    }
}

#[test]
fn auto_update_defaults_on_and_preserves_legacy_opt_out_during_language_recovery() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(legacy.settings.general.auto_update);

    for general in [
        r#"{"language":"zh-CN","autoCheckUpdates":false}"#,
        r#"{"language":"xx","autoCheckUpdates":false}"#,
        r#"{"autoCheckUpdates":false}"#,
    ] {
        let text = format!(r#"{{"version":1,"settings":{{"general":{general}}}}}"#);
        fs::write(&path, text).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.settings.general.auto_update, "{general}");
        assert!(!snapshot.recovered);
    }

    fs::write(
        &path,
        r#"{"version":1,"settings":{"general":{"language":"en","autoCheckUpdates":"no"}}}"#,
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(snapshot.settings.general.language, "en");
    assert!(snapshot.settings.general.auto_update);
}

#[test]
fn auto_update_migration_prefers_the_new_field_and_rewrites_only_the_new_name() {
    for (general, expected) in [
        (serde_json::json!({}), true),
        (serde_json::json!({"autoCheckUpdates": true}), true),
        (serde_json::json!({"autoCheckUpdates": false}), false),
        (serde_json::json!({"autoUpdate": false}), false),
        (
            serde_json::json!({"autoCheckUpdates": false, "autoUpdate": true}),
            true,
        ),
        (
            serde_json::json!({"autoCheckUpdates": true, "autoUpdate": false}),
            false,
        ),
        (
            serde_json::json!({"autoCheckUpdates": false, "autoUpdate": "invalid"}),
            true,
        ),
    ] {
        let directory = TempDir::new().unwrap();
        let mut general = general;
        general["language"] = "en".into();
        general["silentStart"] = true.into();
        general["closeBehavior"] = "background".into();
        let value = serde_json::json!({
            "version": 1,
            "settings": {"general": general, "appearance": {"theme": "dark"}}
        });
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert_eq!(snapshot.settings.general.auto_update, expected, "{general}");
        assert_eq!(snapshot.settings.general.language, "en");
        assert!(snapshot.settings.general.silent_start);
        assert_eq!(
            snapshot.settings.general.close_behavior,
            CloseBehavior::Background
        );
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);

        store.update(snapshot.settings.clone()).unwrap();
        let persisted: serde_json::Value =
            serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
        let persisted_general = &persisted["settings"]["general"];
        assert_eq!(persisted_general["autoUpdate"], expected);
        assert!(persisted_general.get("autoCheckUpdates").is_none());
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings,
            snapshot.settings
        );
    }
}

#[test]
fn background_preferences_default_without_changing_legacy_language() {
    let directory = TempDir::new().unwrap();
    for general in [serde_json::json!({}), serde_json::json!({"language": "en"})] {
        let value = serde_json::json!({"version": 1, "settings": {"general": general}});
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(snapshot.settings.general.close_behavior, CloseBehavior::Ask);
        assert!(snapshot.settings.general.show_menu_bar_icon);
        assert_eq!(
            snapshot.settings.general.language,
            general
                .get("language")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("zh-CN")
        );
        assert!(!snapshot.recovered);
    }
    let explicit_off = serde_json::json!({
        "version": 1,
        "settings": {"general": {"language": "en", "showMenuBarIcon": false}}
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        explicit_off.to_string(),
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!snapshot.settings.general.show_menu_bar_icon);
}

#[test]
fn saved_background_preferences_recover_independently() {
    let directory = TempDir::new().unwrap();
    let cases = [
        (
            serde_json::json!({"language": 17, "autoCheckUpdates": false, "closeBehavior": "background", "showMenuBarIcon": true}),
            "system",
            false,
            CloseBehavior::Background,
            true,
        ),
        (
            serde_json::json!({"language": "en", "autoCheckUpdates": "invalid", "closeBehavior": "quit", "showMenuBarIcon": true}),
            "en",
            true,
            CloseBehavior::Quit,
            true,
        ),
        (
            serde_json::json!({"language": "en", "autoCheckUpdates": false, "closeBehavior": "invalid", "showMenuBarIcon": true}),
            "en",
            false,
            CloseBehavior::Ask,
            true,
        ),
        (
            serde_json::json!({"language": "en", "closeBehavior": 4, "showMenuBarIcon": null}),
            "en",
            true,
            CloseBehavior::Ask,
            true,
        ),
        (
            serde_json::json!({"language": "en", "closeBehavior": "background", "showMenuBarIcon": "yes"}),
            "en",
            true,
            CloseBehavior::Background,
            true,
        ),
    ];
    for (general, language, auto_update, close_behavior, show_menu_bar_icon) in cases {
        let value = serde_json::json!({"version": 1, "settings": {"general": general, "appearance": {"theme": "dark"}}});
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(
            snapshot.settings.general,
            GeneralSettings {
                language: language.into(),
                auto_update,
                update_source: UpdateSource::Github,
                close_behavior,
                release_ui_in_background: false,
                linux_graphics_compatibility: false,
                show_menu_bar_icon,
                show_menu_bar_unread_count: true,
                hide_dock_in_background: false,
                silent_start: false,
                single_key_shortcuts: true,
                startup_view: StartupView::Now,
                download_directory: None,
                ask_download_location: true,
            },
            "{general}"
        );
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);
    }
    let settings = AppSettings {
        general: GeneralSettings {
            language: "invalid".into(),
            auto_update: false,
            update_source: UpdateSource::Github,
            close_behavior: CloseBehavior::Quit,
            release_ui_in_background: true,
            linux_graphics_compatibility: true,
            show_menu_bar_icon: true,
            show_menu_bar_unread_count: false,
            hide_dock_in_background: false,
            silent_start: true,
            single_key_shortcuts: true,
            startup_view: StartupView::Now,
            download_directory: None,
            ask_download_location: true,
        },
        ..Default::default()
    }
    .sanitized();
    assert_eq!(settings.general.language, "system");
    assert!(!settings.general.auto_update);
    assert_eq!(settings.general.close_behavior, CloseBehavior::Quit);
    assert!(settings.general.release_ui_in_background);
    assert!(settings.general.linux_graphics_compatibility);
    assert!(settings.general.show_menu_bar_icon);
    assert!(!settings.general.show_menu_bar_unread_count);
    assert!(settings.general.silent_start);
    assert_eq!(settings.general.startup_view, StartupView::Now);
}

#[test]
fn menu_bar_unread_count_defaults_recovers_persists_and_stays_local_on_sync() {
    let directory = TempDir::new().unwrap();
    for general in [
        serde_json::json!({"language": "en"}),
        serde_json::json!({"language": "en", "showMenuBarUnreadCount": "yes"}),
        serde_json::json!({"language": "en", "showMenuBarUnreadCount": 1}),
    ] {
        let value = serde_json::json!({"version": 1, "settings": {"general": general}});
        fs::write(directory.path().join(SETTINGS_FILE_NAME), value.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(snapshot.settings.general.show_menu_bar_unread_count);
        assert_eq!(snapshot.settings.general.language, "en");
        assert!(!snapshot.recovered);
    }

    let store = SettingsStore::open(directory.path()).unwrap();
    let mut updated = store.get().unwrap().settings;
    updated.general.show_menu_bar_unread_count = false;
    store.update(updated).unwrap();
    assert!(
        !SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .general
            .show_menu_bar_unread_count
    );

    let synced = store
        .apply_synced_settings(false, None, |settings| {
            settings.general.show_menu_bar_unread_count = true;
            settings.general.language = "zh-CN".into();
        })
        .unwrap();
    assert!(!synced.settings.general.show_menu_bar_unread_count);
    assert_eq!(synced.settings.general.language, "zh-CN");
}

#[test]
fn silent_login_preference_defaults_recovers_and_persists_without_changing_other_settings() {
    for value in [
        serde_json::json!({}),
        serde_json::json!({"silentStart": "yes"}),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":{"general":value,"appearance":{"theme":"dark"}}}).to_string()).unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(!snapshot.settings.general.silent_start);
        assert!(!snapshot.recovered);
        let mut general = snapshot.settings.general;
        general.silent_start = true;
        store
            .patch(SettingsPatch {
                general: Some(general),
                ..Default::default()
            })
            .unwrap();
        let restored = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(restored.settings.general.silent_start);
        assert_eq!(restored.settings.appearance.theme, ThemeMode::Dark);
    }
}

#[test]
fn graphics_compatibility_is_opt_in_and_stays_on_this_device() {
    let directory = TempDir::new().unwrap();
    let dir = directory.path();
    let file = dir.join(SETTINGS_FILE_NAME);
    assert!(SettingsStore::startup_general(dir).is_none());
    assert!(!file.exists());
    for general in [
        serde_json::json!({}),
        serde_json::json!({"linuxGraphicsCompatibility": "yes"}),
    ] {
        let contents = serde_json::json!({"version":1,"settings":{"general":general}}).to_string();
        fs::write(&file, &contents).unwrap();
        assert!(
            !SettingsStore::startup_general(dir)
                .unwrap()
                .linux_graphics_compatibility
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), contents);
    }
    let store = SettingsStore::open(dir).unwrap();
    for enabled in [true, false] {
        let mut general = store.get().unwrap().settings.general;
        general.linux_graphics_compatibility = enabled;
        store
            .patch(SettingsPatch {
                general: Some(general),
                ..Default::default()
            })
            .unwrap();
        let restored = store
            .apply_synced_settings(false, None, |next| {
                next.general.linux_graphics_compatibility = !enabled;
            })
            .unwrap();
        assert_eq!(
            restored.settings.general.linux_graphics_compatibility,
            enabled
        );
        assert_eq!(
            SettingsStore::startup_general(dir)
                .unwrap()
                .linux_graphics_compatibility,
            enabled
        );
    }
    fs::write(&file, "not json").unwrap();
    assert!(SettingsStore::startup_general(dir).is_none());
    assert_eq!(fs::read_to_string(&file).unwrap(), "not json");
}

#[test]
fn release_ui_in_background_defaults_off_recovers_and_persists() {
    for value in [
        serde_json::json!({}),
        serde_json::json!({"releaseUiInBackground": "yes"}),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":{"general":value,"appearance":{"theme":"dark"}}})
                .to_string(),
        )
        .unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(!snapshot.settings.general.release_ui_in_background);
        assert!(!snapshot.recovered);
        let mut general = snapshot.settings.general;
        general.release_ui_in_background = true;
        store
            .patch(SettingsPatch {
                general: Some(general),
                ..Default::default()
            })
            .unwrap();
        let restored = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(restored.settings.general.release_ui_in_background);
        assert_eq!(restored.settings.appearance.theme, ThemeMode::Dark);
    }
}

#[test]
fn single_key_shortcuts_default_on_recover_and_persist_off() {
    for value in [
        serde_json::json!({"language": "en", "showMenuBarIcon": false}),
        serde_json::json!({"language": "en", "singleKeyShortcuts": "no"}),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":{"general":value,"appearance":{"theme":"dark"}}}).to_string()).unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(snapshot.settings.general.single_key_shortcuts, "{value}");
        assert_eq!(snapshot.settings.general.language, "en");
        assert!(!snapshot.recovered);
        let mut general = snapshot.settings.general;
        general.single_key_shortcuts = false;
        store
            .patch(SettingsPatch {
                general: Some(general),
                ..Default::default()
            })
            .unwrap();
        let persisted: serde_json::Value =
            serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
        assert_eq!(
            persisted["settings"]["general"]["singleKeyShortcuts"],
            false
        );
        let restored = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!restored.settings.general.single_key_shortcuts);
        assert_eq!(restored.settings.general.language, "en");
        assert_eq!(restored.settings.appearance.theme, ThemeMode::Dark);
    }
}

#[test]
fn startup_view_defaults_to_now_recovers_and_persists() {
    for (value, expected) in [
        // Files written before the setting existed open on the Now page.
        (
            serde_json::json!({"language": "en", "showMenuBarIcon": false}),
            StartupView::Now,
        ),
        (
            serde_json::json!({"language": "en", "startupView": "home"}),
            StartupView::Now,
        ),
        (
            serde_json::json!({"language": "en", "startupView": 1}),
            StartupView::Now,
        ),
        (
            serde_json::json!({"language": "en", "startupView": "inbox"}),
            StartupView::Inbox,
        ),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":{"general":value,"appearance":{"theme":"dark"}}}).to_string()).unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert_eq!(snapshot.settings.general.startup_view, expected, "{value}");
        assert_eq!(snapshot.settings.general.language, "en");
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);
    }
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let snapshot = store.get().unwrap();
    assert_eq!(snapshot.settings.general.startup_view, StartupView::Now);
    let mut general = snapshot.settings.general;
    general.startup_view = StartupView::Inbox;
    store
        .patch(SettingsPatch {
            general: Some(general),
            ..Default::default()
        })
        .unwrap();
    let persisted: serde_json::Value =
        serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
    assert_eq!(persisted["settings"]["general"]["startupView"], "inbox");
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(restored.settings.general.startup_view, StartupView::Inbox);
    // Client input with an unknown value is rejected, not silently changed.
    assert!(
        serde_json::from_value::<SettingsPatch>(
            serde_json::json!({"general": {"startupView": "home"}})
        )
        .is_err()
    );
}

#[test]
fn update_source_defaults_to_github_recovers_and_persists() {
    for (value, expected) in [
        (
            serde_json::json!({"language": "en", "showMenuBarIcon": false}),
            UpdateSource::Github,
        ),
        (
            serde_json::json!({"language": "en", "updateSource": "invalid"}),
            UpdateSource::Github,
        ),
        (
            serde_json::json!({"language": "en", "updateSource": 1}),
            UpdateSource::Github,
        ),
        (
            serde_json::json!({"language": "en", "updateSource": "cnb"}),
            UpdateSource::Cnb,
        ),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":{"general":value,"appearance":{"theme":"dark"}}})
                .to_string(),
        )
        .unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert_eq!(snapshot.settings.general.update_source, expected, "{value}");
        assert_eq!(snapshot.settings.general.language, "en");
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert!(!snapshot.recovered);
    }
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let snapshot = store.get().unwrap();
    assert_eq!(
        snapshot.settings.general.update_source,
        UpdateSource::Github
    );
    let mut general = snapshot.settings.general;
    general.update_source = UpdateSource::Cnb;
    store
        .patch(SettingsPatch {
            general: Some(general),
            ..Default::default()
        })
        .unwrap();
    let persisted: serde_json::Value =
        serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
    assert_eq!(persisted["settings"]["general"]["updateSource"], "cnb");
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(restored.settings.general.update_source, UpdateSource::Cnb);
    assert!(
        serde_json::from_value::<SettingsPatch>(
            serde_json::json!({"general": {"updateSource": "invalid"}})
        )
        .is_err()
    );
}

#[test]
fn inbox_swipe_settings_recover_each_direction_independently() {
    for left in [None, Some(serde_json::json!("unknown"))] {
        let directory = TempDir::new().unwrap();
        let mut mail = serde_json::json!({"swipeRight": "none", "autoCopyVerificationCodes": true});
        if let Some(left) = left {
            mail["swipeLeft"] = left;
        }
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1, "settings":{"mail":mail}}).to_string(),
        )
        .unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let mut saved = store.get().unwrap().settings.mail;
        assert_eq!(saved.swipe_left, SwipeAction::Archive);
        assert_eq!(saved.swipe_right, SwipeAction::None);
        assert!(saved.auto_copy_verification_codes);
        saved.swipe_left = SwipeAction::AiTranslate;
        store
            .patch(SettingsPatch {
                mail: Some(saved.clone()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .mail,
            saved
        );
    }
}

#[test]
fn auto_mark_as_read_defaults_on_repairs_invalid_values_and_persists() {
    assert!(MailSettings::default().auto_mark_as_read);
    for value in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({"autoMarkAsRead": null, "autoCopyVerificationCodes": true})),
        Some(serde_json::json!({"autoMarkAsRead": "no", "autoCopyVerificationCodes": true})),
        Some(serde_json::json!({"autoMarkAsRead": 0, "autoCopyVerificationCodes": true})),
    ] {
        let directory = TempDir::new().unwrap();
        if let Some(mail) = value.as_ref() {
            fs::write(
                directory.path().join(SETTINGS_FILE_NAME),
                serde_json::json!({"version": 1, "settings": {"mail": mail}}).to_string(),
            )
            .unwrap();
        }
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(snapshot.settings.mail.auto_mark_as_read);
        assert!(!snapshot.recovered);
        if value
            .as_ref()
            .and_then(|mail| mail.get("autoCopyVerificationCodes"))
            .is_some()
        {
            assert!(snapshot.settings.mail.auto_copy_verification_codes);
        }
    }
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let updated = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                auto_mark_as_read: false,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(!updated.settings.mail.auto_mark_as_read);
    assert!(
        !SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .auto_mark_as_read
    );
}

#[test]
fn auto_mark_as_read_delay_seconds_validates_and_repairs_invalid_values() {
    assert_eq!(MailSettings::default().auto_mark_as_read_delay_seconds, 0);

    for invalid in [
        serde_json::json!({"autoMarkAsReadDelaySeconds": null, "autoCopyVerificationCodes": true}),
        serde_json::json!({"autoMarkAsReadDelaySeconds": "2s", "autoCopyVerificationCodes": true}),
        serde_json::json!({"autoMarkAsReadDelaySeconds": -1, "autoCopyVerificationCodes": true}),
        serde_json::json!({"autoMarkAsReadDelaySeconds": false, "autoCopyVerificationCodes": true}),
        serde_json::json!({"autoMarkAsReadDelaySeconds": 4, "autoCopyVerificationCodes": true}),
        serde_json::json!({"autoMarkAsReadDelaySeconds": 99, "autoCopyVerificationCodes": true}),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version": 1, "settings": {"mail": invalid}}).to_string(),
        )
        .unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(snapshot.settings.mail.auto_mark_as_read_delay_seconds, 0);
        assert!(snapshot.settings.mail.auto_copy_verification_codes);
        assert!(!snapshot.recovered);
    }

    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    for seconds in AUTO_MARK_AS_READ_DELAY_SECONDS {
        let updated = store
            .patch(SettingsPatch {
                mail: Some(MailSettings {
                    auto_mark_as_read_delay_seconds: seconds,
                    ..MailSettings::default()
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            updated.settings.mail.auto_mark_as_read_delay_seconds,
            seconds
        );
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .mail
                .auto_mark_as_read_delay_seconds,
            seconds
        );
    }

    let err = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                auto_mark_as_read_delay_seconds: 4,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(
        err.field.as_deref(),
        Some("mail.autoMarkAsReadDelaySeconds")
    );
}

#[test]
fn mark_read_on_archive_or_delete_defaults_off_repairs_invalid_values_and_persists() {
    assert!(!MailSettings::default().mark_read_on_archive_or_delete);

    for invalid in [
        Some(serde_json::json!({"markReadOnArchiveOrDelete": null})),
        Some(serde_json::json!({"markReadOnArchiveOrDelete": "yes"})),
        Some(serde_json::json!({"markReadOnArchiveOrDelete": 1})),
    ] {
        let directory = TempDir::new().unwrap();
        let raw = serde_json::json!({
            "version": 1,
            "settings": { "mail": invalid }
        });
        fs::write(directory.path().join(SETTINGS_FILE_NAME), raw.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.settings.mail.mark_read_on_archive_or_delete);
    }

    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let updated = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                mark_read_on_archive_or_delete: true,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(updated.settings.mail.mark_read_on_archive_or_delete);
    assert!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .mark_read_on_archive_or_delete
    );
}

#[test]
fn inbox_view_and_unread_count_scope_defaults_migrate_repair_and_persist() {
    let defaults = MailSettings::default();
    assert_eq!(defaults.inbox_view, InboxView::Focused);
    assert!(!defaults.unread_counts_main_list_only);

    // Invalid values fall back to defaults.
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "mail": {
                    "inboxView": "unknown-view",
                    "unreadCountsMainListOnly": 123
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(repaired.settings.mail.inbox_view, InboxView::Focused);
    assert!(!repaired.settings.mail.unread_counts_main_list_only);

    // Legacy `focusedInbox: false` without `inboxView` migrates to `InboxView::Simple`.
    let legacy_simple = TempDir::new().unwrap();
    fs::write(
        legacy_simple.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "mail": {
                    "focusedInbox": false
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let migrated = SettingsStore::open(legacy_simple.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(migrated.settings.mail.inbox_view, InboxView::Simple);

    // Invalid legacy `focusedInbox` falls back to default `InboxView::Focused`.
    let legacy_bad = TempDir::new().unwrap();
    fs::write(
        legacy_bad.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "mail": {
                    "focusedInbox": "not-a-bool"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        SettingsStore::open(legacy_bad.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .inbox_view,
        InboxView::Focused
    );

    // Explicit `inboxView` takes precedence over legacy `focusedInbox`.
    let explicit = TempDir::new().unwrap();
    fs::write(
        explicit.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "mail": {
                    "inboxView": "focused",
                    "focusedInbox": false
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        SettingsStore::open(explicit.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .inbox_view,
        InboxView::Focused
    );

    let store = SettingsStore::open(directory.path()).unwrap();
    let updated = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                inbox_view: InboxView::Simple,
                unread_counts_main_list_only: true,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(updated.settings.mail.inbox_view, InboxView::Simple);
    assert!(updated.settings.mail.unread_counts_main_list_only);

    let reloaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(reloaded.settings.mail.inbox_view, InboxView::Simple);
    assert!(reloaded.settings.mail.unread_counts_main_list_only);

    let serialized = serde_json::to_value(&reloaded).unwrap();
    assert_eq!(serialized["settings"]["mail"]["inboxView"], "simple");
    assert!(serialized["settings"]["mail"].get("focusedInbox").is_none());
}

#[test]
fn offline_window_defaults_migrates_legacy_prefetch_repairs_and_persists() {
    let defaults = MailSettings::default();
    assert_eq!(defaults.offline_window, OfflineWindow::Off);
    assert!(!defaults.offline_window.is_enabled());
    assert!(OfflineWindow::Days90.exceeds_sync_window(SyncWindow::Days30));
    assert!(!OfflineWindow::Days30.exceeds_sync_window(SyncWindow::Days30));
    assert!(OfflineWindow::All.exceeds_sync_window(SyncWindow::Year1));

    // Legacy `prefetchInboxBodies: true` migrates to `days30`.
    let legacy_on = TempDir::new().unwrap();
    fs::write(
        legacy_on.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": { "mail": { "prefetchInboxBodies": true } }
        })
        .to_string(),
    )
    .unwrap();
    let migrated = SettingsStore::open(legacy_on.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(migrated.settings.mail.offline_window, OfflineWindow::Days30);
    let serialized = serde_json::to_value(&migrated).unwrap();
    assert!(
        serialized["settings"]["mail"]
            .get("prefetchInboxBodies")
            .is_none()
    );

    // Legacy `prefetchInboxBodies: false` and non-bool values stay `off`.
    for raw in [serde_json::json!(false), serde_json::json!("bad")] {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({
                "version": 1,
                "settings": { "mail": { "prefetchInboxBodies": raw } }
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            SettingsStore::open(dir.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .mail
                .offline_window,
            OfflineWindow::Off
        );
    }

    // Explicit `offlineWindow` wins over legacy `prefetchInboxBodies`.
    let explicit = TempDir::new().unwrap();
    fs::write(
        explicit.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": { "mail": { "offlineWindow": "days7", "prefetchInboxBodies": true } }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        SettingsStore::open(explicit.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .offline_window,
        OfflineWindow::Days7
    );

    // Invalid `offlineWindow` is repaired to `off` on load and rejected on patch.
    let invalid = TempDir::new().unwrap();
    fs::write(
        invalid.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": { "mail": { "offlineWindow": "forever" } }
        })
        .to_string(),
    )
    .unwrap();
    let store = SettingsStore::open(invalid.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.mail.offline_window,
        OfflineWindow::Off
    );
    let err = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                offline_window: OfflineWindow::Invalid,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.field.as_deref(), Some("mail.offlineWindow"));

    // Persistence round-trip.
    let updated = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                offline_window: OfflineWindow::All,
                ..MailSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(updated.settings.mail.offline_window, OfflineWindow::All);
    assert_eq!(
        SettingsStore::open(invalid.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .offline_window,
        OfflineWindow::All
    );
}

#[test]
fn notification_scope_compat_with_legacy_priority_only_and_main_list() {
    assert_eq!(
        NotificationSettings::default().effective_scope(),
        NotificationScope::All
    );

    // Legacy file with priorityOnly: true and no scope resolves to PriorityOnly.
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"priorityOnly":true}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let loaded = store.get().unwrap().settings.notifications;
    assert_eq!(loaded.effective_scope(), NotificationScope::PriorityOnly);
    assert!(loaded.priority_only);

    // Switching to MainList clears priority_only.
    let main_list = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                scope: NotificationScope::MainList,
                priority_only: false,
                ..NotificationSettings::default()
            }),
            ..Default::default()
        })
        .unwrap()
        .settings
        .notifications;
    assert_eq!(main_list.scope, NotificationScope::MainList);
    assert_eq!(main_list.effective_scope(), NotificationScope::MainList);
    assert!(!main_list.priority_only);

    // Switching to PriorityOnly keeps priority_only in sync as true.
    let priority = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                scope: NotificationScope::PriorityOnly,
                priority_only: false,
                ..NotificationSettings::default()
            }),
            ..Default::default()
        })
        .unwrap()
        .settings
        .notifications;
    assert_eq!(priority.scope, NotificationScope::PriorityOnly);
    assert!(priority.priority_only);

    // Switching back to All without explicitly resetting `priority_only: false`
    // must honor the explicit `scope: All` and clear `priority_only`.
    let back_to_all = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                scope: NotificationScope::All,
                ..priority
            }),
            ..Default::default()
        })
        .unwrap()
        .settings
        .notifications;
    assert_eq!(back_to_all.scope, NotificationScope::All);
    assert_eq!(back_to_all.effective_scope(), NotificationScope::All);
    assert!(!back_to_all.priority_only);
}

#[test]
fn notification_actions_default_canonicalize_allow_empty_and_repair_invalid_values() {
    let default_actions = vec![
        NotificationAction::Star,
        NotificationAction::Read,
        NotificationAction::Archive,
    ];
    assert_eq!(NotificationSettings::default().actions, default_actions);

    // Legacy file without `actions` loads the default set.
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":true}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.notifications.actions,
        default_actions
    );

    // Out-of-order duplicates are canonicalized and deduplicated.
    let saved = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                actions: vec![
                    NotificationAction::Delete,
                    NotificationAction::Read,
                    NotificationAction::Delete,
                    NotificationAction::Star,
                ],
                ..NotificationSettings::default()
            }),
            ..Default::default()
        })
        .unwrap()
        .settings
        .notifications;
    assert_eq!(
        saved.actions,
        vec![
            NotificationAction::Star,
            NotificationAction::Read,
            NotificationAction::Delete,
        ]
    );

    // Explicit empty list stays empty (user hid every button).
    let cleared = store
        .patch(SettingsPatch {
            notifications: Some(NotificationSettings {
                actions: Vec::new(),
                ..saved
            }),
            ..Default::default()
        })
        .unwrap()
        .settings
        .notifications;
    assert!(cleared.actions.is_empty());

    // Hand-edited invalid values fall back to the default set without losing other fields.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":false,"actions":["star","bogus"]}}}"#,
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path()).unwrap();
    let loaded = repaired.get().unwrap().settings.notifications;
    assert!(!loaded.enabled);
    assert_eq!(loaded.actions, default_actions);
}

#[test]
fn verification_mail_mark_read_defaults_off_repairs_invalid_values_and_persists() {
    assert!(!MailSettings::default().mark_verification_mail_read_after_copy);
    for value in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({"markVerificationMailReadAfterCopy": "yes"})),
        Some(serde_json::json!({"markVerificationMailReadAfterCopy": 1})),
        Some(serde_json::json!({"markVerificationMailReadAfterCopy": null})),
        Some(serde_json::Value::Null),
    ] {
        let directory = TempDir::new().unwrap();
        let mut settings =
            serde_json::json!({"general":{"language":"en"},"appearance":{"theme":"dark"}});
        if let Some(value) = value {
            settings["mail"] = value;
        }
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":settings}).to_string(),
        )
        .unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(
            !snapshot
                .settings
                .mail
                .mark_verification_mail_read_after_copy
        );
        assert!(!snapshot.recovered);
        let mut mail = snapshot.settings.mail;
        mail.mark_verification_mail_read_after_copy = true;
        store
            .patch(SettingsPatch {
                mail: Some(mail),
                ..Default::default()
            })
            .unwrap();
        let reopened = SettingsStore::open(directory.path()).unwrap();
        let restored = reopened.get().unwrap();
        assert!(
            restored
                .settings
                .mail
                .mark_verification_mail_read_after_copy
        );
        assert!(!restored.settings.mail.trash_verification_mail_after_copy);
        assert_eq!(restored.settings.general.language, "en");
        assert_eq!(restored.settings.appearance.theme, ThemeMode::Dark);
        let mut mail = restored.settings.mail;
        mail.mark_verification_mail_read_after_copy = false;
        reopened
            .patch(SettingsPatch {
                mail: Some(mail),
                ..Default::default()
            })
            .unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
        assert_eq!(
            saved["settings"]["mail"]["markVerificationMailReadAfterCopy"],
            false
        );
        assert!(
            saved["settings"]["general"]
                .get("markVerificationMailReadAfterCopy")
                .is_none()
        );
    }
}

#[test]
fn malformed_verification_mark_read_ipc_is_rejected() {
    for value in [
        serde_json::json!("yes"),
        serde_json::json!(1),
        serde_json::Value::Null,
    ] {
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "mail": {"markVerificationMailReadAfterCopy": value}
            }))
            .is_err()
        );
    }
}

#[test]
fn verification_mail_cleanup_defaults_off_repairs_invalid_values_and_persists() {
    assert!(!MailSettings::default().trash_verification_mail_after_copy);
    for value in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({"trashVerificationMailAfterCopy": "yes"})),
        Some(serde_json::json!({"trashVerificationMailAfterCopy": null})),
        Some(serde_json::Value::Null),
    ] {
        let directory = TempDir::new().unwrap();
        let mut settings =
            serde_json::json!({"general":{"language":"en"},"appearance":{"theme":"dark"}});
        if let Some(value) = value {
            settings["mail"] = value;
        }
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version":1,"settings":settings}).to_string(),
        )
        .unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(!snapshot.settings.mail.trash_verification_mail_after_copy);
        assert!(!snapshot.recovered);
        let mut mail = snapshot.settings.mail;
        mail.trash_verification_mail_after_copy = true;
        store
            .patch(SettingsPatch {
                mail: Some(mail),
                ..Default::default()
            })
            .unwrap();
        let reopened = SettingsStore::open(directory.path()).unwrap();
        let restored = reopened.get().unwrap();
        assert!(restored.settings.mail.trash_verification_mail_after_copy);
        assert_eq!(restored.settings.general.language, "en");
        assert_eq!(restored.settings.appearance.theme, ThemeMode::Dark);
        let mut mail = restored.settings.mail;
        mail.trash_verification_mail_after_copy = false;
        reopened
            .patch(SettingsPatch {
                mail: Some(mail),
                ..Default::default()
            })
            .unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&file_text(&directory, SETTINGS_FILE_NAME)).unwrap();
        assert_eq!(
            saved["settings"]["mail"]["trashVerificationMailAfterCopy"],
            false
        );
        assert!(
            saved["settings"]["general"]
                .get("trashVerificationMailAfterCopy")
                .is_none()
        );
    }
}

#[test]
fn malformed_verification_cleanup_ipc_is_rejected() {
    for value in [
        serde_json::json!("yes"),
        serde_json::json!(1),
        serde_json::Value::Null,
    ] {
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "mail": {"trashVerificationMailAfterCopy": value}
            }))
            .is_err()
        );
    }
}

#[test]
fn automatic_code_copy_is_opt_in_repairs_invalid_values_and_persists() {
    for value in [
        serde_json::Value::Null,
        serde_json::json!("yes"),
        serde_json::json!(1),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            serde_json::json!({"version": 1, "settings": {
                "mail": {"autoCopyVerificationCodes": value, "trashVerificationMailAfterCopy": true},
                "notifications": {"enabled": false}
            }}).to_string(),
        ).unwrap();
        let store = SettingsStore::open(directory.path()).unwrap();
        let snapshot = store.get().unwrap();
        assert!(!snapshot.recovered);
        assert!(!snapshot.settings.mail.auto_copy_verification_codes);
        assert!(snapshot.settings.mail.trash_verification_mail_after_copy);
        assert!(!snapshot.settings.notifications.enabled);
        let mut mail = snapshot.settings.mail;
        mail.auto_copy_verification_codes = true;
        store
            .patch(SettingsPatch {
                mail: Some(mail),
                ..Default::default()
            })
            .unwrap();
        let restored = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(restored.settings.mail.auto_copy_verification_codes);
        assert!(!restored.settings.notifications.enabled);
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "mail": {"autoCopyVerificationCodes": value}
            }))
            .is_err()
        );
    }
    let old: MailSettings = serde_json::from_value(serde_json::json!({
        "trashVerificationMailAfterCopy": true
    }))
    .unwrap();
    assert!(!old.auto_copy_verification_codes);
    assert!(!MailSettings::default().auto_copy_verification_codes);
}

#[test]
fn native_close_choice_preserves_current_settings_and_versions_the_commit() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    // Another window's edit lands while the native close prompt is open.
    let latest = store
        .patch(SettingsPatch {
            general: Some(GeneralSettings {
                language: "en".into(),
                auto_update: false,
                show_menu_bar_icon: true,
                ..Default::default()
            }),
            appearance: Some(AppearanceSettings {
                theme: ThemeMode::Dark,
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    let chosen = store.set_close_behavior(CloseBehavior::Background).unwrap();
    let mut expected = latest.settings;
    expected.general.close_behavior = CloseBehavior::Background;
    assert_eq!(chosen.settings, expected);
    assert_eq!(chosen.revision, latest.revision + 1);
    assert!(chosen.stored);
    assert!(!chosen.recovered);
    let restored = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(restored.settings, expected);
    assert_eq!(restored.revision, 0);
    assert_eq!(restored.effective_locale, SupportedLocale::En);
}

#[test]
fn failed_native_close_choice_does_not_change_memory_or_revision() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    fs::create_dir(directory.path().join(SETTINGS_FILE_NAME)).unwrap();
    assert!(store.set_close_behavior(CloseBehavior::Quit).is_err());
    assert_eq!(store.get().unwrap(), before);
}

#[test]
fn mcp_is_off_by_default_and_only_its_own_setter_changes_it() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap();
    assert!(!initial.settings.mcp.enabled);

    let enabled = store.set_mcp_enabled(true).unwrap();
    assert!(enabled.settings.mcp.enabled);
    assert_eq!(enabled.revision, initial.revision + 1);

    // A whole-object save from the UI cannot flip the switch.
    let mut sent = enabled.settings.clone();
    sent.mcp.enabled = false;
    let saved = store.update(sent).unwrap();
    assert!(saved.settings.mcp.enabled);

    let reopened = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(reopened.settings.mcp.enabled);
    assert!(!store.set_mcp_enabled(false).unwrap().settings.mcp.enabled);
}

#[test]
fn mcp_allow_trash_is_off_by_default_and_only_its_own_setter_changes_it() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap();
    assert!(!initial.settings.mcp.allow_trash);

    // Enabling allowTrash while MCP is off must be rejected without writing.
    let denied = store.set_mcp_allow_trash(true).unwrap_err();
    assert_eq!(denied.code, ErrorCode::Conflict);
    assert_eq!(store.get().unwrap(), initial);

    let mcp_on = store.set_mcp_enabled(true).unwrap();
    let allowed = store.set_mcp_allow_trash(true).unwrap();
    assert!(allowed.settings.mcp.allow_trash);
    assert_eq!(allowed.revision, mcp_on.revision + 1);

    let mut sent = allowed.settings.clone();
    sent.mcp.allow_trash = false;
    let saved = store.update(sent).unwrap();
    assert!(saved.settings.mcp.allow_trash);

    let reopened = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(reopened.settings.mcp.allow_trash);
    assert!(
        !store
            .set_mcp_allow_trash(false)
            .unwrap()
            .settings
            .mcp
            .allow_trash
    );

    // Turning MCP off clears allowTrash so re-enabling MCP requires explicit re-confirmation.
    let _ = store.set_mcp_allow_trash(true).unwrap();
    let mcp_off = store.set_mcp_enabled(false).unwrap();
    assert!(!mcp_off.settings.mcp.enabled);
    assert!(!mcp_off.settings.mcp.allow_trash);
    let re_enabled = store.set_mcp_enabled(true).unwrap();
    assert!(re_enabled.settings.mcp.enabled);
    assert!(!re_enabled.settings.mcp.allow_trash);

    // Legacy settings.json without allowTrash loads with false.
    let legacy_dir = TempDir::new().unwrap();
    fs::write(
        legacy_dir.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"mcp":{"enabled":true}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(legacy_dir.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(legacy.settings.mcp.enabled && !legacy.settings.mcp.allow_trash);

    // If a file already has enabled: false and allowTrash: true, turning allowTrash off still works.
    let stale_dir = TempDir::new().unwrap();
    fs::write(
        stale_dir.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"mcp":{"enabled":false,"allowTrash":true}}}"#,
    )
    .unwrap();
    let stale_store = SettingsStore::open(stale_dir.path()).unwrap();
    assert!(stale_store.set_mcp_allow_trash(true).is_err());
    let turned_off = stale_store.set_mcp_allow_trash(false).unwrap();
    assert!(!turned_off.settings.mcp.enabled);
    assert!(!turned_off.settings.mcp.allow_trash);

    // A leftover allowTrash never becomes live: enabling MCP starts clean, so
    // the Trash permission can only come back through its own confirmation.
    let stale_again = SettingsStore::open(stale_dir.path()).unwrap();
    let enabled_clean = stale_again.set_mcp_enabled(true).unwrap();
    assert!(enabled_clean.settings.mcp.enabled);
    assert!(!enabled_clean.settings.mcp.allow_trash);
}

#[test]
fn mcp_read_html_is_off_by_default_and_only_its_own_setter_changes_it() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap();
    assert!(!initial.settings.mcp.read_html);

    // Enabling readHtml while MCP is off must be rejected without writing.
    let denied = store.set_mcp_read_html(true).unwrap_err();
    assert_eq!(denied.code, ErrorCode::Conflict);
    assert_eq!(store.get().unwrap(), initial);

    let mcp_on = store.set_mcp_enabled(true).unwrap();
    let allowed = store.set_mcp_read_html(true).unwrap();
    assert!(allowed.settings.mcp.read_html);
    assert_eq!(allowed.revision, mcp_on.revision + 1);

    // Generic settings update preserves mcp.read_html (cannot overwrite it).
    let mut sent = allowed.settings.clone();
    sent.mcp.read_html = false;
    let saved = store.update(sent).unwrap();
    assert!(saved.settings.mcp.read_html);

    let reopened = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(reopened.settings.mcp.read_html);
    assert!(
        !store
            .set_mcp_read_html(false)
            .unwrap()
            .settings
            .mcp
            .read_html
    );

    // Turning MCP off clears readHtml so re-enabling MCP starts clean.
    let _ = store.set_mcp_read_html(true).unwrap();
    let mcp_off = store.set_mcp_enabled(false).unwrap();
    assert!(!mcp_off.settings.mcp.enabled);
    assert!(!mcp_off.settings.mcp.read_html);
    let re_enabled = store.set_mcp_enabled(true).unwrap();
    assert!(re_enabled.settings.mcp.enabled);
    assert!(!re_enabled.settings.mcp.read_html);

    // Turning off a stale readHtml: true while MCP is disabled still succeeds.
    let stale_dir = TempDir::new().unwrap();
    fs::write(
        stale_dir.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"mcp":{"enabled":false,"readHtml":true}}}"#,
    )
    .unwrap();
    let stale_store = SettingsStore::open(stale_dir.path()).unwrap();
    assert!(stale_store.set_mcp_read_html(true).is_err());
    let turned_off = stale_store.set_mcp_read_html(false).unwrap();
    assert!(!turned_off.settings.mcp.enabled);
    assert!(!turned_off.settings.mcp.read_html);
}

#[test]
fn mcp_max_connections_and_excluded_accounts_validate_clamp_and_survive_toggles() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap().settings.mcp;
    assert_eq!(initial.max_connections, DEFAULT_MCP_MAX_CONNECTIONS);
    assert!(initial.excluded_accounts.is_empty());

    // Bounds validation on write.
    assert!(
        store
            .set_mcp_max_connections(MIN_MCP_MAX_CONNECTIONS - 1)
            .is_err()
    );
    assert!(
        store
            .set_mcp_max_connections(MAX_MCP_MAX_CONNECTIONS + 1)
            .is_err()
    );
    assert_eq!(
        store
            .set_mcp_max_connections(MIN_MCP_MAX_CONNECTIONS)
            .unwrap()
            .settings
            .mcp
            .max_connections,
        MIN_MCP_MAX_CONNECTIONS
    );
    assert_eq!(
        store
            .set_mcp_max_connections(MAX_MCP_MAX_CONNECTIONS)
            .unwrap()
            .settings
            .mcp
            .max_connections,
        MAX_MCP_MAX_CONNECTIONS
    );

    // Excluded accounts validation, trimming, and deduplication.
    assert!(store.set_mcp_excluded_accounts(vec!["".into()]).is_err());
    assert!(store.set_mcp_excluded_accounts(vec!["  ".into()]).is_err());
    assert!(
        store
            .set_mcp_excluded_accounts(vec!["acc\n1".into()])
            .is_err()
    );
    let excluded = store
        .set_mcp_excluded_accounts(vec![" acc-1 ".into(), "acc-2".into(), "acc-1".into()])
        .unwrap();
    assert_eq!(
        excluded.settings.mcp.excluded_accounts,
        vec!["acc-1".to_owned(), "acc-2".to_owned()]
    );

    // Turning MCP on/off preserves maxConnections and excludedAccounts (unlike allowTrash/readHtml).
    let _ = store.set_mcp_enabled(true).unwrap();
    let _ = store.set_mcp_allow_trash(true).unwrap();
    let off = store.set_mcp_enabled(false).unwrap();
    assert!(!off.settings.mcp.allow_trash);
    assert_eq!(off.settings.mcp.max_connections, MAX_MCP_MAX_CONNECTIONS);
    assert_eq!(
        off.settings.mcp.excluded_accounts,
        vec!["acc-1".to_owned(), "acc-2".to_owned()]
    );

    // Generic settings update preserves mcp.max_connections and mcp.excluded_accounts.
    let mut sent = off.settings.clone();
    sent.mcp.max_connections = 8;
    sent.mcp.excluded_accounts = vec!["other".into()];
    let saved = store.update(sent).unwrap();
    assert_eq!(saved.settings.mcp.max_connections, MAX_MCP_MAX_CONNECTIONS);
    assert_eq!(
        saved.settings.mcp.excluded_accounts,
        vec!["acc-1".to_owned(), "acc-2".to_owned()]
    );

    // Load-time clamping for hand-edited settings files.
    for (raw, expected) in [
        (999_u32, MAX_MCP_MAX_CONNECTIONS),
        (1_u32, MIN_MCP_MAX_CONNECTIONS),
    ] {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE_NAME),
            format!(r#"{{"version":1,"settings":{{"mcp":{{"maxConnections":{raw}}}}}}}"#),
        )
        .unwrap();
        let loaded = SettingsStore::open(dir.path()).unwrap().get().unwrap();
        assert_eq!(loaded.settings.mcp.max_connections, expected);
    }
}

fn translation(edit: impl FnOnce(&mut TranslationSettings)) -> TranslationSettings {
    let mut settings = TranslationSettings::default();
    edit(&mut settings);
    settings
}

fn proxy(host: &str, port: u16) -> ServiceRoute {
    ServiceRoute::Proxy {
        proxy_kind: ProxyKind::Socks5,
        host: host.into(),
        port,
        username: String::new(),
    }
}

fn proxy_as(username: &str) -> ServiceRoute {
    match proxy("proxy.example", 1080) {
        ServiceRoute::Proxy {
            proxy_kind,
            host,
            port,
            ..
        } => ServiceRoute::Proxy {
            proxy_kind,
            host,
            port,
            username: username.into(),
        },
        ServiceRoute::Inherit | ServiceRoute::Direct => unreachable!(),
    }
}

fn field_of(settings: TranslationSettings) -> Option<String> {
    settings.normalized().err().and_then(|error| error.field)
}

#[test]
fn translation_defaults_use_the_keyless_service_and_stay_private() {
    let defaults = TranslationSettings::default();
    assert_eq!(
        defaults.provider,
        Some(TranslationProviderId::MicrosoftFree)
    );
    assert_eq!(defaults.consented_provider, None);
    assert_eq!(defaults.route, ServiceRoute::Inherit);
    assert_eq!(defaults.target_language, "auto");
    assert!(defaults.suggest && !defaults.include_quotes);
    assert!(defaults.never_suggest.is_empty() && defaults.always_translate.is_empty());
    assert_eq!(AppSettings::default().translation, defaults);
}

#[test]
fn translation_settings_serialize_in_the_documented_shape() {
    let settings = translation(|s| {
        s.provider = Some(TranslationProviderId::Microsoft);
        s.route = proxy("proxy.example", 1080);
    });
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["provider"], "microsoft");
    assert_eq!(json["microsoftRegion"], "");
    assert_eq!(json["targetLanguage"], "auto");
    assert_eq!(
        json["route"],
        serde_json::json!({"kind": "proxy", "proxyKind": "socks5", "host": "proxy.example", "port": 1080, "username": ""})
    );
    assert_eq!(
        serde_json::to_value(ServiceRoute::Direct).unwrap(),
        serde_json::json!({"kind": "direct"})
    );
}

#[test]
fn translation_input_is_validated_per_field() {
    assert_eq!(
        field_of(translation(|s| s.target_language = "xx".into())).as_deref(),
        Some("translation.targetLanguage")
    );
    assert_eq!(
        field_of(translation(|s| s.target_language = "zh-hans".into())).as_deref(),
        Some("translation.targetLanguage")
    );
    for ok in ["auto", "zh-Hans", "nb"] {
        assert!(
            translation(|s| s.target_language = ok.into())
                .normalized()
                .is_ok()
        );
    }
    for bad in [
        vec!["E".to_owned()],
        vec!["EN".into()],
        vec!["en1".into()],
        vec!["abcd".into()],
        vec!["zh-Hans".into()],
    ] {
        assert_eq!(
            field_of(translation(|s| s.never_suggest = bad.clone())).as_deref(),
            Some("translation.neverSuggest")
        );
        assert_eq!(
            field_of(translation(|s| s.always_translate = bad.clone())).as_deref(),
            Some("translation.alwaysTranslate")
        );
    }
    let many: Vec<String> = (0..65u8)
        .map(|n| format!("{}{}", char::from(b'a' + n / 26), char::from(b'a' + n % 26)))
        .collect();
    assert!(many.iter().all(|c| (2..=3).contains(&c.len())));
    assert_eq!(
        field_of(translation(|s| s.never_suggest = many.clone())).as_deref(),
        Some("translation.neverSuggest")
    );
    for bad in ["West", "west europe", "west_europe", &"a".repeat(41)] {
        assert_eq!(
            field_of(translation(|s| s.microsoft_region = bad.into())).as_deref(),
            Some("translation.microsoftRegion")
        );
    }
    for ok in ["", "westeurope", "east-us-2", &"a".repeat(40)] {
        assert!(
            translation(|s| s.microsoft_region = ok.into())
                .normalized()
                .is_ok()
        );
    }
}

#[test]
fn language_lists_are_sorted_unique_and_exclusive() {
    let normalized = translation(|s| {
        s.never_suggest = vec!["fr".into(), "de".into(), "fr".into()];
        s.always_translate = vec!["ja".into(), "ko".into()];
    })
    .normalized()
    .unwrap();
    assert_eq!(normalized.never_suggest, ["de", "fr"]);
    assert_eq!(
        field_of(translation(|s| {
            s.never_suggest = vec!["fr".into()];
            s.always_translate = vec!["de".into(), "fr".into()];
        }))
        .as_deref(),
        Some("translation.alwaysTranslate")
    );
}

#[test]
fn translation_proxy_needs_a_plain_host_and_a_port() {
    assert!(
        translation(|s| s.route = proxy("127.0.0.1", 8080))
            .normalized()
            .is_ok()
    );
    for host in ["", "a b", "a\tb", "a\nb", &"h".repeat(256)] {
        assert_eq!(
            field_of(translation(|s| s.route = proxy(host, 80))).as_deref(),
            Some("translation.route.host"),
            "{host:?}"
        );
    }
    assert!(
        translation(|s| s.route = proxy(&"h".repeat(255), 80))
            .normalized()
            .is_ok()
    );
    assert_eq!(
        field_of(translation(|s| s.route = proxy("host", 0))).as_deref(),
        Some("translation.route.port")
    );
}

#[test]
fn translation_proxy_username_follows_the_account_proxy_rule() {
    for ok in ["", "alice", " padded ", "名字", &"u".repeat(255)] {
        let normalized = translation(|s| s.route = proxy_as(ok))
            .normalized()
            .unwrap();
        assert_eq!(normalized.route, proxy_as(ok), "kept as typed: {ok:?}");
    }
    for bad in [
        "   ",
        "\t",
        "a\nb",
        "a\u{0}b",
        &"u".repeat(256),
        &"名".repeat(86),
    ] {
        assert_eq!(
            field_of(translation(|s| s.route = proxy_as(bad))).as_deref(),
            Some("translation.route.username"),
            "{bad:?}"
        );
    }
}

#[test]
fn a_route_saved_without_a_username_still_loads() {
    let route: ServiceRoute = serde_json::from_str(
        r#"{"kind":"proxy","proxyKind":"httpConnect","host":"p","port":8080}"#,
    )
    .unwrap();
    assert!(matches!(route, ServiceRoute::Proxy { username, .. } if username.is_empty()));
}

#[test]
fn a_bad_stored_username_is_dropped_but_the_proxy_stays() {
    let directory = TempDir::new().unwrap();
    for (username, expected) in [(r#""bad\nname""#, ""), ("42", ""), (r#""alice""#, "alice")] {
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(
                r#"{{"version":1,"settings":{{"translation":{{
                "route":{{"kind":"proxy","proxyKind":"socks5","host":"p","port":1080,"username":{username}}}}}}}}}"#
            ),
        )
        .unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.recovered);
        assert_eq!(
            snapshot.settings.translation.route,
            ServiceRoute::Proxy {
                proxy_kind: ProxyKind::Socks5,
                host: "p".into(),
                port: 1080,
                username: expected.into(),
            }
        );
        assert!(snapshot.settings.translation.clone().normalized().is_ok());
    }
}

#[test]
fn patching_translation_replaces_only_that_section() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                accent_color: "#112233".into(),
                ..AppearanceSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    let chosen = translation(|s| {
        s.provider = Some(TranslationProviderId::Google);
        s.consented_provider = Some(TranslationProviderId::Google);
        s.never_suggest = vec!["fr".into()];
    });
    let snapshot = store
        .patch(SettingsPatch {
            translation: Some(chosen.clone()),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(snapshot.settings.translation, chosen);
    assert_eq!(snapshot.settings.appearance.accent_color, "#112233");
    let rejected = store.patch(SettingsPatch {
        translation: Some(translation(|s| s.target_language = "xx".into())),
        ..SettingsPatch::default()
    });
    assert_eq!(
        rejected.unwrap_err().field.as_deref(),
        Some("translation.targetLanguage")
    );
    let reopened = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(reopened.get().unwrap().settings.translation, chosen);
}

#[test]
fn a_hand_edited_translation_section_falls_back_per_field() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"},"translation":{
            "provider":"nonsense","consentedProvider":"deepl","microsoftRegion":"Bad Region",
            "route":{"kind":"proxy","proxyKind":"socks5","host":"","port":1},
            "targetLanguage":"xx","suggest":false,"neverSuggest":["fr","DE","fr"],
            "alwaysTranslate":["fr","ja"],"includeQuotes":"yes"}}}"#,
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(
        !snapshot.recovered,
        "one bad field must not discard the file"
    );
    assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
    let t = snapshot.settings.translation;
    // An unknown service loses only itself and falls back to the default.
    assert_eq!(t.provider, Some(TranslationProviderId::MicrosoftFree));
    assert_eq!(t.consented_provider, Some(TranslationProviderId::Deepl));
    assert_eq!(t.microsoft_region, "");
    assert_eq!(t.route, ServiceRoute::Inherit);
    assert_eq!(t.target_language, "auto");
    assert!(!t.suggest, "a valid field keeps its value");
    assert!(!t.include_quotes);
    // "DE" is invalid so the whole list falls back; "fr" is kept out of the never list.
    assert!(t.never_suggest.is_empty());
    assert_eq!(t.always_translate, ["fr", "ja"]);
    // Whatever was loaded passes validation as is.
    assert!(t.clone().normalized().is_ok());
}

#[test]
fn a_translation_section_of_the_wrong_type_is_ignored() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"translation":[1,2]}}"#,
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!snapshot.recovered);
    assert_eq!(
        snapshot.settings.translation,
        TranslationSettings::default()
    );
}

#[test]
fn a_saved_off_choice_survives_and_a_missing_one_gets_the_default() {
    let load = |translation: &str| {
        let directory = TempDir::new().unwrap();
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(r#"{{"version":1,"settings":{{"translation":{translation}}}}}"#),
        )
        .unwrap();
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .translation
    };
    assert_eq!(load(r#"{"provider":null}"#).provider, None);
    assert_eq!(
        load(r#"{"suggest":false}"#).provider,
        Some(TranslationProviderId::MicrosoftFree)
    );
    assert_eq!(
        load(r#"{"provider":"googleFree"}"#).provider,
        Some(TranslationProviderId::GoogleFree)
    );
}

#[test]
fn only_the_browser_channels_work_without_a_key() {
    let keyless: Vec<_> = TranslationProviderId::ALL
        .into_iter()
        .filter(|p| !p.needs_key())
        .collect();
    assert_eq!(
        keyless,
        [
            TranslationProviderId::MicrosoftFree,
            TranslationProviderId::GoogleFree,
            TranslationProviderId::Ai
        ]
    );
    assert_eq!(
        serde_json::to_value(TranslationProviderId::GoogleFree).unwrap(),
        "googleFree"
    );
}

// ------------------------------------------------------------------- ai

fn ai_connection(name: &str) -> crate::ai::AiConnection {
    crate::ai::AiConnection {
        id: Uuid::new_v4().to_string(),
        provider_id: "custom".into(),
        name: name.into(),
        protocol: crate::ai::AiProtocol::OpenaiCompatible,
        base_url: "https://api.example.com/v1".into(),
        use_proxy: false,
        header_names: Vec::new(),
        models: Vec::new(),
    }
}

#[test]
fn only_the_ai_update_changes_the_ai_section() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let connection = ai_connection("A");
    let id = connection.id.clone();
    store
        .update_ai(|ai| {
            ai.connections.push(connection);
            Ok(())
        })
        .unwrap();

    // The general patch has no `ai` field, so a client cannot send one.
    assert!(serde_json::from_str::<SettingsPatch>(r#"{"ai":{"connections":[]}}"#).is_err());
    let patched = store
        .patch(serde_json::from_str::<SettingsPatch>(r#"{"appearance":{"theme":"dark"}}"#).unwrap())
        .unwrap();
    assert_eq!(patched.settings.ai.connections.len(), 1);
    // `update` replaces everything else but keeps `ai`.
    let replaced = store.update(AppSettings::default()).unwrap();
    assert_eq!(replaced.settings.ai.connections[0].id, id);
    let reopened = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(reopened.get().unwrap().settings.ai.connections[0].id, id);
}

#[test]
fn a_failed_ai_update_changes_nothing() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let before = store.get().unwrap();
    let error = store
        .update_ai(|ai| {
            ai.connections.push(ai_connection("  "));
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.field.as_deref(), Some("ai.connections"));
    let error: Result<(), AppError> = store.update_ai(|_| Err(AppError::validation("x")));
    assert!(error.is_err());
    assert_eq!(store.get().unwrap(), before);
    assert!(!directory.path().join(SETTINGS_FILE_NAME).exists());
}

#[test]
fn a_damaged_ai_section_loses_only_the_damaged_part() {
    let directory = TempDir::new().unwrap();
    let good = ai_connection("Good");
    let other = ai_connection("Other");
    let text = serde_json::json!({
        "version": 1,
        "settings": {
            "appearance": {"theme": "dark"},
            "ai": {
                "connections": [good, {"id": 7}, "junk", other],
                "defaultModel": {"connectionId": good.id, "modelId": "m", "name": "M", "contextLength": null, "outputLength": null},
                "route": {"kind": "proxy", "proxyKind": "socks5", "host": "p.example", "port": 1080, "username": 5}
            }
        }
    });
    fs::write(directory.path().join(SETTINGS_FILE_NAME), text.to_string()).unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!snapshot.recovered);
    assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
    let ai = snapshot.settings.ai;
    assert_eq!(ai.connections.len(), 2);
    assert_eq!(ai.default_model.unwrap().connection_id, good.id);
    // A bad username is dropped; the proxy itself stays.
    assert!(
        matches!(ai.route, ServiceRoute::Proxy { ref host, ref username, .. } if host == "p.example" && username.is_empty())
    );

    // Wrong types all the way down: the rest of the file survives.
    for ai in [
        serde_json::json!("text"),
        serde_json::json!(null),
        serde_json::json!({"connections": 5, "defaultModel": 3, "route": "x"}),
        serde_json::json!({"connections": [{"id": "not-a-uuid", "providerId": "x", "name": "n", "protocol": "anthropic", "baseUrl": "ftp://x", "useProxy": false}]}),
    ] {
        let text = serde_json::json!({
            "version": 1,
            "settings": {"appearance": {"theme": "dark"}, "ai": ai}
        });
        fs::write(directory.path().join(SETTINGS_FILE_NAME), text.to_string()).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.recovered, "{ai}");
        assert_eq!(snapshot.settings.appearance.theme, ThemeMode::Dark);
        assert_eq!(snapshot.settings.ai, AiSettings::default(), "{ai}");
    }
}

#[test]
fn a_default_model_on_a_missing_connection_is_dropped_when_loading() {
    let directory = TempDir::new().unwrap();
    let text = serde_json::json!({
        "version": 1,
        "settings": {"ai": {
            "connections": [],
            "defaultModel": {"connectionId": Uuid::new_v4().to_string(), "modelId": "m", "name": "M", "contextLength": 1, "outputLength": 2}
        }}
    });
    fs::write(directory.path().join(SETTINGS_FILE_NAME), text.to_string()).unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(snapshot.settings.ai.default_model, None);
}

#[test]
fn the_shared_route_keeps_its_wire_shape() {
    let route: ServiceRoute = serde_json::from_str(
        r#"{"kind":"proxy","proxyKind":"httpConnect","host":"h","port":8080,"username":"u"}"#,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&route).unwrap(),
        serde_json::json!({"kind":"proxy","proxyKind":"httpConnect","host":"h","port":8080,"username":"u"})
    );
    assert_eq!(route.validate("ai.route"), Ok(()));
    let bad = ServiceRoute::Proxy {
        proxy_kind: ProxyKind::Socks5,
        host: "h".into(),
        port: 0,
        username: String::new(),
    };
    assert_eq!(
        bad.validate("ai.route").unwrap_err().field.as_deref(),
        Some("ai.route.port")
    );
}

const AI_ID: &str = "6f1f3d3e-8a40-4a39-9d3c-0f5f7a6b2c11";

fn consent(id: &str, url: &str) -> AiConsent {
    AiConsent {
        connection_id: id.into(),
        base_url: url.into(),
    }
}

#[test]
fn the_ai_consent_is_validated_and_normalized_with_the_ai_url_rules() {
    assert_eq!(TranslationSettings::default().consented_ai, None);
    let ok = translation(|s| {
        s.provider = Some(TranslationProviderId::Ai);
        s.consented_ai = Some(consent(AI_ID, " https://api.example.com/v1/ "));
    })
    .normalized()
    .unwrap();
    assert_eq!(
        ok.consented_ai,
        Some(consent(AI_ID, "https://api.example.com/v1"))
    );
    for bad in [
        consent("not-a-uuid", "https://api.example.com/v1"),
        consent(AI_ID, "ftp://api.example.com"),
        consent(AI_ID, ""),
        consent(AI_ID, "https://user:pw@api.example.com/v1"),
    ] {
        assert_eq!(
            field_of(translation(|s| s.consented_ai = Some(bad))).as_deref(),
            Some("translation.consentedAi")
        );
    }
    let json = serde_json::to_value(translation(|s| {
        s.provider = Some(TranslationProviderId::Ai);
        s.consented_ai = Some(consent(AI_ID, "https://api.example.com/v1"));
    }))
    .unwrap();
    assert_eq!(json["provider"], "ai");
    assert_eq!(
        json["consentedAi"],
        serde_json::json!({"connectionId": AI_ID, "baseUrl": "https://api.example.com/v1"})
    );
    assert!(!TranslationProviderId::Ai.needs_key());
    assert_eq!(TranslationProviderId::Ai.as_str(), "ai");
}

#[test]
fn a_hand_edited_ai_consent_and_translation_model_are_repaired() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"translation":{
                "provider":"ai","consentedProvider":"ai","consentedAi":{"connectionId":5}},
              "ai":{"connections":[],"translationModel":{"connectionId":7}}}}"#,
    )
    .unwrap();
    let snapshot = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!snapshot.recovered);
    let t = snapshot.settings.translation;
    assert_eq!(t.provider, Some(TranslationProviderId::Ai));
    assert_eq!(t.consented_provider, Some(TranslationProviderId::Ai));
    assert_eq!(t.consented_ai, None);
    assert_eq!(snapshot.settings.ai.translation_model, None);

    // A well-formed value with an unusable URL loses only itself.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        format!(
            r#"{{"version":1,"settings":{{"translation":{{
                "provider":"ai","consentedAi":{{"connectionId":"{AI_ID}","baseUrl":"ftp://x"}}}}}}}}"#
        ),
    )
    .unwrap();
    let t = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .translation;
    assert_eq!(t.consented_ai, None);
    assert!(t.normalized().is_ok());
}

#[test]
fn the_assistant_width_has_a_default_a_range_and_survives_other_layout_edits() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join(SETTINGS_FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"settings":{"layout":{"navWidth":300}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.assistant_width, 380);

    for patch in [
        serde_json::json!({ "layout": { "assistantWidth": 450 } }),
        serde_json::json!({ "layout": { "listWidth": 510 } }),
    ] {
        store.patch(serde_json::from_value(patch).unwrap()).unwrap();
    }
    let layout = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap()
        .settings
        .layout;
    assert_eq!((layout.assistant_width, layout.list_width), (450, 510));

    for width in [319, 561] {
        let patch =
            serde_json::from_value(serde_json::json!({ "layout": { "assistantWidth": width } }))
                .unwrap();
        let error = store.patch(patch).unwrap_err();
        assert_eq!(error.field.as_deref(), Some("layout.assistantWidth"));
    }

    fs::write(
        &path,
        r#"{"version":1,"settings":{"layout":{"assistantWidth":99999}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.layout.assistant_width, 560);
}

#[test]
fn now_settings_default_for_old_files_patch_normalized_and_repair_per_field() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"notifications":{"enabled":false}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(store.get().unwrap().settings.now, NowSettings::default());

    let saved = store
        .patch(SettingsPatch {
            now: Some(NowSettings {
                arrangement: NowArrangement::Fixed,
                order: vec!["inbox".into(), "Bad".into(), "later".into(), "inbox".into()],
                hidden: vec!["codes".into(), "x-y".into()],
                ..NowSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(saved.settings.now.arrangement, NowArrangement::Fixed);
    assert_eq!(saved.settings.now.order, ["inbox", "later"]);
    assert_eq!(saved.settings.now.hidden, ["codes"]);
    assert!(!saved.settings.notifications.enabled);
    // A patch without `now` leaves it alone.
    let other = store
        .patch(SettingsPatch {
            badge: Some(BadgeSettings::default()),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(other.settings.now, saved.settings.now);

    for (text, arrangement, order, hidden) in [
        (
            r#"{"version":1,"settings":{"now":{"arrangement":7,"order":["a"],"hidden":["b"]},"layout":{"navWidth":300}}}"#,
            NowArrangement::Auto,
            vec!["a"],
            vec!["b"],
        ),
        (
            r#"{"version":1,"settings":{"now":{"arrangement":"fixed","order":["a",2],"hidden":["Bad","b"]},"layout":{"navWidth":300}}}"#,
            NowArrangement::Fixed,
            vec![],
            vec!["b"],
        ),
        (
            r#"{"version":1,"settings":{"now":"fixed","layout":{"navWidth":300}}}"#,
            NowArrangement::Auto,
            vec![],
            vec![],
        ),
    ] {
        let directory = TempDir::new().unwrap();
        fs::write(directory.path().join(SETTINGS_FILE_NAME), text).unwrap();
        let snapshot = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!snapshot.recovered, "{text}");
        assert_eq!(snapshot.settings.layout.nav_width, 300, "{text}");
        assert_eq!(snapshot.settings.now.arrangement, arrangement, "{text}");
        assert_eq!(snapshot.settings.now.order, order, "{text}");
        assert_eq!(snapshot.settings.now.hidden, hidden, "{text}");
    }
}

#[test]
fn sidebar_settings_default_patch_merge_and_repair_per_field() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"layout":{"navWidth":300}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap();
    assert_eq!(initial.settings.layout.nav_width, 300);
    assert_eq!(initial.settings.layout.sidebar, SidebarSettings::default());

    let saved = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                sidebar: Some(SidebarSettings {
                    header: vec!["inbox".into(), "junk".into(), "Bad".into()],
                    main: vec!["unread".into(), "junk".into(), "starred".into()],
                    more: vec!["inbox".into(), "drafts".into()],
                    hidden: vec!["inbox".into(), "now".into(), "contacts".into()],
                    ..SidebarSettings::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(saved.settings.layout.nav_width, 300);
    assert_eq!(saved.settings.layout.sidebar.header, ["inbox", "junk"]);
    assert_eq!(saved.settings.layout.sidebar.main, ["unread", "starred"]);
    assert_eq!(saved.settings.layout.sidebar.more, ["drafts"]);
    assert_eq!(saved.settings.layout.sidebar.hidden, ["now", "contacts"]);

    // Updating another layout field leaves `sidebar` intact.
    let other = store
        .patch(SettingsPatch {
            layout: Some(LayoutSettingsPatch {
                nav_width: Some(320),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(other.settings.layout.nav_width, 320);
    assert_eq!(other.settings.layout.sidebar, saved.settings.layout.sidebar);

    for (text, expected) in [
        (
            r#"{"version":1,"settings":{"layout":{"navWidth":300,"sidebar":{"header":7,"main":["inbox"],"more":["drafts"],"hidden":["now"]}}}}"#,
            SidebarSettings {
                header: vec![],
                main: vec!["inbox".into()],
                more: vec!["drafts".into()],
                hidden: vec!["now".into()],
                ..SidebarSettings::default()
            },
        ),
        (
            r#"{"version":1,"settings":{"layout":{"navWidth":300,"sidebar":{"header":["inbox",2],"main":["starred"],"more":["inbox","trash"]}}}}"#,
            SidebarSettings {
                header: vec![],
                main: vec!["starred".into()],
                more: vec!["trash".into()],
                hidden: vec![],
                ..SidebarSettings::default()
            },
        ),
        (
            r#"{"version":1,"settings":{"layout":{"navWidth":300,"sidebar":"bad"}}}"#,
            SidebarSettings::default(),
        ),
    ] {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join(SETTINGS_FILE_NAME), text).unwrap();
        let snapshot = SettingsStore::open(dir.path()).unwrap().get().unwrap();
        assert!(!snapshot.recovered, "{text}");
        assert_eq!(snapshot.settings.layout.nav_width, 300, "{text}");
        assert_eq!(snapshot.settings.layout.sidebar, expected, "{text}");
    }
}

#[test]
fn download_directory_is_host_controlled_and_recovers_safely() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let initial = store.get().unwrap();
    assert_eq!(initial.settings.general.download_directory, None);
    assert!(initial.settings.general.ask_download_location);

    let first_dir = directory.path().join("downloads");
    let first_path = first_dir.to_string_lossy().into_owned();
    let second_dir = directory.path().join("archive");
    let second_path = second_dir.to_string_lossy().into_owned();

    // Ordinary patches cannot set or overwrite the download directory.
    let patched = store
        .patch(SettingsPatch {
            general: Some(GeneralSettings {
                download_directory: Some(first_path.clone()),
                ask_download_location: false,
                ..initial.settings.general.clone()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(patched.settings.general.download_directory, None);
    assert!(!patched.settings.general.ask_download_location);

    // Validation rejects relative, empty, or NUL-containing paths.
    assert!(
        store
            .set_download_directory(Some("relative/path".into()))
            .is_err()
    );
    assert!(store.set_download_directory(Some("   ".into())).is_err());
    assert!(
        store
            .set_download_directory(Some(format!("{first_path}\0bad")))
            .is_err()
    );

    // First host pick stores the folder and turns off per-file prompting.
    let picked = store
        .set_download_directory(Some(first_path.clone()))
        .unwrap();
    assert_eq!(
        picked.settings.general.download_directory.as_deref(),
        Some(first_path.as_str())
    );
    assert!(!picked.settings.general.ask_download_location);

    // Users may turn prompting back on while keeping the default folder.
    let ask_again = store
        .patch(SettingsPatch {
            general: Some(GeneralSettings {
                download_directory: Some(second_path.clone()),
                ask_download_location: true,
                ..picked.settings.general.clone()
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        ask_again.settings.general.download_directory.as_deref(),
        Some(first_path.as_str())
    );
    assert!(ask_again.settings.general.ask_download_location);

    // Replacing an existing folder preserves the current prompting preference.
    let replaced = store
        .set_download_directory(Some(second_path.clone()))
        .unwrap();
    assert_eq!(
        replaced.settings.general.download_directory.as_deref(),
        Some(second_path.as_str())
    );
    assert!(replaced.settings.general.ask_download_location);

    // Reloading from disk keeps both values.
    let reopened = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        reopened.settings.general.download_directory.as_deref(),
        Some(second_path.as_str())
    );
    assert!(reopened.settings.general.ask_download_location);

    // Clearing resets the folder and restores per-file prompting.
    let cleared = store.set_download_directory(None).unwrap();
    assert_eq!(cleared.settings.general.download_directory, None);
    assert!(cleared.settings.general.ask_download_location);

    // Corrupted JSON fields recover independently without dropping other settings.
    let corrupt = serde_json::json!({
        "version": 1,
        "settings": {
            "general": {
                "language": "en",
                "downloadDirectory": 123,
                "askDownloadLocation": "no"
            }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        corrupt.to_string(),
    )
    .unwrap();
    let recovered = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!recovered.recovered);
    assert_eq!(recovered.settings.general.language, "en");
    assert_eq!(recovered.settings.general.download_directory, None);
    assert!(recovered.settings.general.ask_download_location);
}

#[test]
fn security_trusted_image_sources_normalize_sanitize_and_detect_restrictions() {
    let directory = tempfile::tempdir().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    // Valid senders and domains normalize (lowercased, deduplicated, sorted, optional leading @ stripped).
    let updated = store
        .patch(SettingsPatch {
            security: Some(SecuritySettings {
                remote_images: RemoteImagePolicy::Ask,
                sender_avatars: false,
                trusted_image_senders: vec![
                    " Bob@Example.COM ".into(),
                    "alice@example.com".into(),
                    "bob@example.com".into(),
                ],
                trusted_image_domains: vec![
                    "@News.Example.com".into(),
                    "example.org".into(),
                    "news.example.com".into(),
                ],
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(
        updated.settings.security.trusted_image_senders,
        vec!["alice@example.com", "bob@example.com"]
    );
    assert_eq!(
        updated.settings.security.trusted_image_domains,
        vec!["example.org", "news.example.com"]
    );

    // Invalid sender / domain entries are rejected with field-level validation errors.
    let bad_sender = store
        .patch(SettingsPatch {
            security: Some(SecuritySettings {
                trusted_image_senders: vec!["not-an-email".into()],
                ..SecuritySettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap_err();
    assert_eq!(bad_sender.code, ErrorCode::Validation);
    assert_eq!(
        bad_sender.field.as_deref(),
        Some("security.trustedImageSenders")
    );

    for invalid_domain in [
        "",
        "@",
        "localhost",
        "127.0.0.1",
        "[::1]",
        "user@example.com",
        "https://example.com",
        ".example.com",
        "example.com.",
        "exa mple.com",
        "-bad.example.com",
    ] {
        let err = store
            .patch(SettingsPatch {
                security: Some(SecuritySettings {
                    trusted_image_domains: vec![invalid_domain.into()],
                    ..SecuritySettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation, "input: {invalid_domain}");
        assert_eq!(
            err.field.as_deref(),
            Some("security.trustedImageDomains"),
            "input: {invalid_domain}"
        );
    }

    // Over-limit lists are rejected.
    let too_many_senders: Vec<String> = (0..=MAX_TRUSTED_IMAGE_SENDERS)
        .map(|i| format!("user{i}@example.com"))
        .collect();
    assert_eq!(
        store
            .patch(SettingsPatch {
                security: Some(SecuritySettings {
                    trusted_image_senders: too_many_senders,
                    ..SecuritySettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap_err()
            .field
            .as_deref(),
        Some("security.trustedImageSenders")
    );

    // Restriction detection distinguishes narrowing from expanding permissions.
    let ask_empty = SecuritySettings::default();
    let ask_one_sender = SecuritySettings {
        trusted_image_senders: vec!["alice@example.com".into()],
        ..SecuritySettings::default()
    };
    let ask_two_senders = SecuritySettings {
        trusted_image_senders: vec!["alice@example.com".into(), "bob@example.com".into()],
        ..SecuritySettings::default()
    };
    let ask_with_domain = SecuritySettings {
        trusted_image_domains: vec!["example.com".into()],
        ..SecuritySettings::default()
    };
    let automatic = SecuritySettings {
        remote_images: RemoteImagePolicy::Automatic,
        ..SecuritySettings::default()
    };
    let never = SecuritySettings {
        remote_images: RemoteImagePolicy::Never,
        ..SecuritySettings::default()
    };
    assert!(!ask_empty.remote_images_restricted_by(&ask_one_sender));
    assert!(!ask_one_sender.remote_images_restricted_by(&ask_two_senders));
    assert!(!ask_empty.remote_images_restricted_by(&ask_with_domain));
    assert!(!ask_empty.remote_images_restricted_by(&automatic));
    assert!(ask_two_senders.remote_images_restricted_by(&ask_one_sender));
    assert!(ask_with_domain.remote_images_restricted_by(&ask_empty));
    assert!(automatic.remote_images_restricted_by(&ask_empty));
    assert!(ask_empty.remote_images_restricted_by(&never));

    // Hand-edited settings.json recovers per-field and drops invalid entries.
    let hand_edited = serde_json::json!({
        "version": 1,
        "settings": {
            "security": {
                "remoteImages": "ask",
                "senderAvatars": false,
                "trustedImageSenders": ["Good@Example.com", "invalid"],
                "trustedImageDomains": ["@Sub.Example.com", "127.0.0.1", "bad"]
            }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        hand_edited.to_string(),
    )
    .unwrap();
    let loaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!loaded.recovered);
    assert!(!loaded.settings.security.sender_avatars);
    assert_eq!(
        loaded.settings.security.trusted_image_senders,
        vec!["good@example.com"]
    );
    assert_eq!(
        loaded.settings.security.trusted_image_domains,
        vec!["sub.example.com"]
    );

    // Wrong JSON type for trustedImageDomains drops only that field.
    let wrong_type = serde_json::json!({
        "version": 1,
        "settings": {
            "security": {
                "remoteImages": "ask",
                "senderAvatars": "not-a-bool",
                "trustedImageSenders": ["ok@example.com"],
                "trustedImageDomains": "not-an-array"
            }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        wrong_type.to_string(),
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!repaired.recovered);
    assert!(repaired.settings.security.sender_avatars);
    assert_eq!(
        repaired.settings.security.trusted_image_senders,
        vec!["ok@example.com"]
    );
    assert!(repaired.settings.security.trusted_image_domains.is_empty());

    // Partial security section missing senderAvatars upgrades to default true.
    let partial_security = serde_json::json!({
        "version": 1,
        "settings": {
            "security": {
                "remoteImages": "ask"
            }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        partial_security.to_string(),
    )
    .unwrap();
    let partial_loaded = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!partial_loaded.recovered);
    assert!(partial_loaded.settings.security.sender_avatars);
}

#[test]
fn network_settings_validate_repair_and_migrate_legacy_service_routes() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.network.route,
        DefaultNetworkRoute::System
    );

    // Invalid custom proxy host/port/username are rejected with field names.
    for (route, expected_field) in [
        (
            DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::Socks5,
                host: "bad host".into(),
                port: 1080,
                username: String::new(),
                image_proxy_dns: false,
            },
            "network.route.host",
        ),
        (
            DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::HttpConnect,
                host: "proxy.internal".into(),
                port: 0,
                username: String::new(),
                image_proxy_dns: false,
            },
            "network.route.port",
        ),
        (
            DefaultNetworkRoute::Custom {
                proxy_kind: ProxyKind::Socks5,
                host: "proxy.internal".into(),
                port: 1080,
                username: "bad\nuser".into(),
                image_proxy_dns: false,
            },
            "network.route.username",
        ),
    ] {
        let err = store
            .patch(SettingsPatch {
                network: Some(NetworkSettings { route }),
                ..SettingsPatch::default()
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some(expected_field));
    }

    // Valid custom proxy saves and reloads cleanly.
    let saved = store
        .patch(SettingsPatch {
            network: Some(NetworkSettings {
                route: DefaultNetworkRoute::Custom {
                    proxy_kind: ProxyKind::Socks5,
                    host: "127.0.0.1".into(),
                    port: 7890,
                    username: "alice".into(),
                    image_proxy_dns: true,
                },
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(
        saved.settings.network.route,
        DefaultNetworkRoute::Custom {
            proxy_kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: 7890,
            username: "alice".into(),
            image_proxy_dns: true,
        }
    );

    // Pre-network settings.json migrates legacy direct translation & AI routes to inherit,
    // while keeping explicit custom proxies untouched.
    let legacy_direct = serde_json::json!({
        "version": 1,
        "settings": {
            "translation": { "route": { "kind": "direct" } },
            "ai": { "route": { "kind": "direct" } }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        legacy_direct.to_string(),
    )
    .unwrap();
    let migrated = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!migrated.recovered);
    assert_eq!(migrated.settings.network.route, DefaultNetworkRoute::System);
    assert_eq!(migrated.settings.translation.route, ServiceRoute::Inherit);
    assert_eq!(migrated.settings.ai.route, ServiceRoute::Inherit);

    let legacy_proxy = serde_json::json!({
        "version": 1,
        "settings": {
            "translation": {
                "route": { "kind": "proxy", "proxyKind": "httpConnect", "host": "127.0.0.1", "port": 8080, "username": "" }
            },
            "ai": {
                "route": { "kind": "proxy", "proxyKind": "socks5", "host": "127.0.0.1", "port": 1080, "username": "bob" }
            }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        legacy_proxy.to_string(),
    )
    .unwrap();
    let kept_proxy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(matches!(
        kept_proxy.settings.translation.route,
        ServiceRoute::Proxy { port: 8080, .. }
    ));
    assert!(matches!(
        kept_proxy.settings.ai.route,
        ServiceRoute::Proxy { port: 1080, .. }
    ));

    // Once the `network` key exists, an explicit `direct` choice on translation / AI is preserved.
    let explicit_direct = serde_json::json!({
        "version": 1,
        "settings": {
            "network": { "route": { "kind": "system" } },
            "translation": { "route": { "kind": "direct" } },
            "ai": { "route": { "kind": "direct" } }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        explicit_direct.to_string(),
    )
    .unwrap();
    let preserved = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(preserved.settings.translation.route, ServiceRoute::Direct);
    assert_eq!(preserved.settings.ai.route, ServiceRoute::Direct);

    // Hand-edited broken network section falls back cleanly to System without recovering the whole file.
    let damaged = serde_json::json!({
        "version": 1,
        "settings": {
            "network": { "route": { "kind": "custom", "proxyKind": "socks5", "host": "bad host", "port": 0 } }
        }
    });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        damaged.to_string(),
    )
    .unwrap();
    let repaired = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!repaired.recovered);
    assert_eq!(repaired.settings.network.route, DefaultNetworkRoute::System);
}

#[test]
fn window_translucency_defaults_on_and_persists_when_disabled() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let mut appearance = store.get().unwrap().settings.appearance;
    assert!(appearance.window_translucency);
    appearance.window_translucency = false;
    store
        .patch(SettingsPatch {
            appearance: Some(appearance.clone()),
            ..SettingsPatch::default()
        })
        .unwrap();
    let reopened = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(reopened.get().unwrap().settings.appearance, appearance);

    // Hand-edited invalid windowTranslucency falls back to true without discarding sibling fields.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","windowTranslucency":"off"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert!(sanitized.settings.appearance.window_translucency);
}

#[test]
fn app_icon_defaults_persists_validates_and_sanitizes() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.appearance.app_icon,
        AppIcon::Dark
    );

    // Legacy file without `appIcon` loads as Dark.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let legacy = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!legacy.recovered);
    assert_eq!(legacy.settings.appearance.app_icon, AppIcon::Dark);

    // Persisting Light round-trips cleanly.
    let updated = store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                app_icon: AppIcon::Light,
                ..AppearanceSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(updated.settings.appearance.app_icon, AppIcon::Light);
    assert!(file_text(&directory, SETTINGS_FILE_NAME).contains("\"appIcon\": \"light\""));
    assert_eq!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .appearance
            .app_icon,
        AppIcon::Light
    );

    // Invalid value via API update is rejected with appearance.appIcon validation error.
    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"appearance":{"appIcon":"neon"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("appearance.appIcon"));

    // Hand-edited invalid appIcon falls back to Dark while keeping sibling fields intact.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","appIcon":"neon"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(sanitized.settings.appearance.app_icon, AppIcon::Dark);
}

#[test]
fn sidebar_motion_defaults_persists_validates_and_sanitizes() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let legacy = store.get().unwrap();
    assert!(!legacy.recovered);
    assert_eq!(
        legacy.settings.appearance.sidebar_motion,
        SidebarMotion::Full
    );

    for (mode, wire) in [
        (SidebarMotion::Selection, "\"sidebarMotion\": \"selection\""),
        (SidebarMotion::Off, "\"sidebarMotion\": \"off\""),
    ] {
        let updated = store
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    sidebar_motion: mode,
                    ..AppearanceSettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap();
        assert_eq!(updated.settings.appearance.sidebar_motion, mode);
        assert!(file_text(&directory, SETTINGS_FILE_NAME).contains(wire));
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .appearance
                .sidebar_motion,
            mode
        );
    }

    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"appearance":{"sidebarMotion":"bouncy"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("appearance.sidebarMotion"));

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","sidebarMotion":"bouncy"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        sanitized.settings.appearance.sidebar_motion,
        SidebarMotion::Full
    );
}

#[test]
fn sidebar_folder_style_defaults_persists_validates_and_sanitizes() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let legacy = store.get().unwrap();
    assert!(!legacy.recovered);
    assert_eq!(
        legacy.settings.appearance.sidebar_folder_style,
        SidebarFolderStyle::Standard
    );

    for (style, wire) in [
        (
            SidebarFolderStyle::Compact,
            "\"sidebarFolderStyle\": \"compact\"",
        ),
        (
            SidebarFolderStyle::Standard,
            "\"sidebarFolderStyle\": \"standard\"",
        ),
    ] {
        let updated = store
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    sidebar_folder_style: style,
                    ..AppearanceSettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap();
        assert_eq!(updated.settings.appearance.sidebar_folder_style, style);
        assert!(file_text(&directory, SETTINGS_FILE_NAME).contains(wire));
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .appearance
                .sidebar_folder_style,
            style
        );
    }

    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"appearance":{"sidebarFolderStyle":"tree"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("appearance.sidebarFolderStyle"));

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","sidebarFolderStyle":"tree"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        sanitized.settings.appearance.sidebar_folder_style,
        SidebarFolderStyle::Standard
    );
}

#[test]
fn tag_indicator_defaults_persists_validates_and_sanitizes() {
    let directory = TempDir::new().unwrap();
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    let legacy = store.get().unwrap();
    assert!(!legacy.recovered);
    assert_eq!(
        legacy.settings.appearance.tag_indicator,
        TagIndicatorStyle::DotAndName
    );

    for (style, wire) in [
        (TagIndicatorStyle::DotOnly, "\"tagIndicator\": \"dotOnly\""),
        (TagIndicatorStyle::Hidden, "\"tagIndicator\": \"hidden\""),
        (
            TagIndicatorStyle::DotAndName,
            "\"tagIndicator\": \"dotAndName\"",
        ),
    ] {
        let updated = store
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    tag_indicator: style,
                    ..AppearanceSettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap();
        assert_eq!(updated.settings.appearance.tag_indicator, style);
        assert!(file_text(&directory, SETTINGS_FILE_NAME).contains(wire));
    }

    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"appearance":{"tagIndicator":"pill"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("appearance.tagIndicator"));

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","tagIndicator":"pill"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        sanitized.settings.appearance.tag_indicator,
        TagIndicatorStyle::DotAndName
    );
}

#[test]
fn mail_sync_interval_defaults_persists_validates_and_repairs() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.mail.sync_interval,
        SyncInterval::Minute1
    );

    // Persisting Seconds30 round-trips cleanly.
    let updated = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                sync_interval: SyncInterval::Seconds30,
                ..MailSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(updated.settings.mail.sync_interval, SyncInterval::Seconds30);
    assert!(file_text(&directory, SETTINGS_FILE_NAME).contains("\"syncInterval\": \"seconds30\""));
    assert_eq!(
        SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .mail
            .sync_interval,
        SyncInterval::Seconds30
    );

    // Manual round-trips cleanly.
    let manual = store
        .patch(SettingsPatch {
            mail: Some(MailSettings {
                sync_interval: SyncInterval::Manual,
                ..MailSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert_eq!(manual.settings.mail.sync_interval, SyncInterval::Manual);

    // Invalid value via API update is rejected with mail.syncInterval validation error.
    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"mail":{"syncInterval":"hourly"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("mail.syncInterval"));

    // Hand-edited invalid syncInterval falls back to Minute1 while preserving sibling fields.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"mail":{"syncWindow":"days90","syncInterval":"hourly"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.mail.sync_window, SyncWindow::Days90);
    assert_eq!(sanitized.settings.mail.sync_interval, SyncInterval::Minute1);
}

#[test]
fn appearance_collapse_long_threads_persists_and_repairs_invalid_types() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert!(
        store
            .get()
            .unwrap()
            .settings
            .appearance
            .collapse_long_threads
    );

    let updated = store
        .patch(SettingsPatch {
            appearance: Some(AppearanceSettings {
                collapse_long_threads: false,
                ..AppearanceSettings::default()
            }),
            ..SettingsPatch::default()
        })
        .unwrap();
    assert!(!updated.settings.appearance.collapse_long_threads);
    assert!(
        !SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap()
            .settings
            .appearance
            .collapse_long_threads
    );

    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"threadExpand":"unreadAndLatest","collapseLongThreads":"no"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(
        sanitized.settings.appearance.thread_expand,
        ThreadExpand::UnreadAndLatest
    );
    assert!(sanitized.settings.appearance.collapse_long_threads);
}

#[test]
fn appearance_fold_quoted_replies_persists_migrates_legacy_booleans_and_repairs_invalid_values() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.appearance.fold_quoted_replies,
        QuoteFoldMode::Always
    );
    assert!(QuoteFoldMode::Always.should_fold(false));
    assert!(QuoteFoldMode::Always.should_fold(true));
    assert!(!QuoteFoldMode::ConversationOnly.should_fold(false));
    assert!(QuoteFoldMode::ConversationOnly.should_fold(true));
    assert!(!QuoteFoldMode::Never.should_fold(false));
    assert!(!QuoteFoldMode::Never.should_fold(true));

    for mode in [QuoteFoldMode::ConversationOnly, QuoteFoldMode::Never] {
        let updated = store
            .patch(SettingsPatch {
                appearance: Some(AppearanceSettings {
                    fold_quoted_replies: mode,
                    ..AppearanceSettings::default()
                }),
                ..SettingsPatch::default()
            })
            .unwrap();
        assert_eq!(updated.settings.appearance.fold_quoted_replies, mode);
        assert_eq!(
            SettingsStore::open(directory.path())
                .unwrap()
                .get()
                .unwrap()
                .settings
                .appearance
                .fold_quoted_replies,
            mode
        );
    }

    // Legacy v0.9.15 boolean values migrate cleanly on disk and in E2EE JSON payloads.
    for (raw, expected) in [
        ("false", QuoteFoldMode::Never),
        ("true", QuoteFoldMode::Always),
    ] {
        fs::write(
            directory.path().join(SETTINGS_FILE_NAME),
            format!(r#"{{"version":1,"settings":{{"appearance":{{"foldQuotedReplies":{raw}}}}}}}"#),
        )
        .unwrap();
        let migrated = SettingsStore::open(directory.path())
            .unwrap()
            .get()
            .unwrap();
        assert!(!migrated.recovered);
        assert_eq!(migrated.settings.appearance.fold_quoted_replies, expected);

        let e2ee_deserialized: AppearanceSettings =
            serde_json::from_str(&format!(r#"{{"foldQuotedReplies":{raw}}}"#)).unwrap();
        assert_eq!(e2ee_deserialized.fold_quoted_replies, expected);
    }

    // Invalid value on disk is repaired back to default without marking the file recovered.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"threadExpand":"unreadAndLatest","foldQuotedReplies":"no"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(
        sanitized.settings.appearance.thread_expand,
        ThreadExpand::UnreadAndLatest
    );
    assert_eq!(
        sanitized.settings.appearance.fold_quoted_replies,
        QuoteFoldMode::Always
    );

    // Invalid IPC patch is rejected with a validation error on appearance.foldQuotedReplies.
    let invalid_patch: SettingsPatch =
        serde_json::from_str(r#"{"appearance":{"foldQuotedReplies":"bogus"}}"#).unwrap();
    let err = store.patch(invalid_patch).unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert_eq!(err.field.as_deref(), Some("appearance.foldQuotedReplies"));
}

#[test]
fn appearance_conversation_mode_defaults_to_list_and_reader_and_recovers_invalid_values() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();
    assert_eq!(
        store.get().unwrap().settings.appearance.conversation_mode,
        ConversationMode::ListAndReader
    );

    // Omitting conversationMode in an existing settings.json falls back to ListAndReader.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark"}}}"#,
    )
    .unwrap();
    let omitted = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!omitted.recovered);
    assert_eq!(
        omitted.settings.appearance.conversation_mode,
        ConversationMode::ListAndReader
    );

    // Hand-edited invalid conversationMode falls back to ListAndReader while preserving sibling fields.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        r#"{"version":1,"settings":{"appearance":{"theme":"dark","conversationMode":"invalidMode"}}}"#,
    )
    .unwrap();
    let sanitized = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!sanitized.recovered);
    assert_eq!(sanitized.settings.appearance.theme, ThemeMode::Dark);
    assert_eq!(
        sanitized.settings.appearance.conversation_mode,
        ConversationMode::ListAndReader
    );
}

#[test]
fn account_groups_and_tree_order_normalize_validate_recover_and_clean_on_remove() {
    let directory = TempDir::new().unwrap();
    let store = SettingsStore::open(directory.path()).unwrap();

    let g1 = Uuid::new_v4();
    let g2 = Uuid::new_v4();
    let a1 = Uuid::new_v4();
    let a2 = Uuid::new_v4();
    let a3 = Uuid::new_v4();
    let unknown_group = Uuid::new_v4();

    // Normalize trimmed name, uppercase hex color -> lowercase, intra-group dedup,
    // prune unknown group token & grouped account token, append missing group token.
    let saved = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountOrder": [a1, a2, a3],
                    "accountGroups": [
                        {
                            "id": g1,
                            "name": "  Work  ",
                            "color": "#2563EB",
                            "accountIds": [a1, a1]
                        },
                        {
                            "id": g2,
                            "name": "Personal",
                            "color": "",
                            "accountIds": [a2]
                        }
                    ],
                    "accountTreeOrder": [
                        format!("group:{unknown_group}"),
                        format!("account:{a1}"),
                        format!("account:{a3}"),
                        format!("account:{a3}"),
                        format!("group:{g1}")
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

    assert_eq!(saved.settings.layout.account_groups.len(), 2);
    assert_eq!(saved.settings.layout.account_groups[0].name, "Work");
    assert_eq!(
        saved.settings.layout.account_groups[0].color.as_deref(),
        Some("#2563eb")
    );
    assert_eq!(
        saved.settings.layout.account_groups[0].account_ids,
        vec![a1]
    );
    assert_eq!(saved.settings.layout.account_groups[1].color, None);
    assert_eq!(
        saved.settings.layout.account_tree_order,
        vec![
            format!("account:{a3}"),
            format!("group:{g1}"),
            format!("group:{g2}"),
        ]
    );

    // Patching unrelated layout.sidebar must preserve accountGroups and accountTreeOrder.
    let after_sidebar = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "sidebar": { "header": ["inbox"], "main": [], "more": [], "hidden": [] }
                }
            }))
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        after_sidebar.settings.layout.account_groups,
        saved.settings.layout.account_groups
    );
    assert_eq!(
        after_sidebar.settings.layout.account_tree_order,
        saved.settings.layout.account_tree_order
    );

    // Reject duplicate group ID, cross-group duplicate member, invalid name (empty, >40 chars, control),
    // and invalid tree order token with exact field names.
    for invalid_groups in [
        serde_json::json!([
            { "id": g1, "name": "A", "accountIds": [] },
            { "id": g1, "name": "B", "accountIds": [] }
        ]),
        serde_json::json!([
            { "id": g1, "name": "A", "accountIds": [a1] },
            { "id": g2, "name": "B", "accountIds": [a1] }
        ]),
        serde_json::json!([{ "id": g1, "name": "   ", "accountIds": [] }]),
        serde_json::json!([{ "id": g1, "name": "x".repeat(41), "accountIds": [] }]),
        serde_json::json!([{ "id": g1, "name": "bad\nname", "accountIds": [] }]),
        serde_json::json!([{ "id": g1, "name": "BadColor", "color": "blue", "accountIds": [] }]),
        serde_json::json!([{ "id": g1, "name": "Extra", "unknownKey": true, "accountIds": [] }]),
    ] {
        let patch: SettingsPatch = serde_json::from_value(serde_json::json!({
            "layout": { "accountGroups": invalid_groups }
        }))
        .unwrap();
        let err = store.patch(patch).unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some("layout.accountGroups"));
    }

    for invalid_order in [
        serde_json::json!(["bad-token"]),
        serde_json::json!([format!("folder:{a1}")]),
        serde_json::json!(["group:not-a-uuid"]),
    ] {
        let patch: SettingsPatch = serde_json::from_value(serde_json::json!({
            "layout": { "accountTreeOrder": invalid_order }
        }))
        .unwrap();
        let err = store.patch(patch).unwrap_err();
        assert_eq!(err.code, ErrorCode::Validation);
        assert_eq!(err.field.as_deref(), Some("layout.accountTreeOrder"));
    }

    // 40-char non-ASCII name is accepted.
    let forty_chars = "组".repeat(40);
    let ok_40 = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": [{ "id": g1, "name": forty_chars, "accountIds": [a1] }]
                }
            }))
            .unwrap(),
        )
        .unwrap();
    assert_eq!(ok_40.settings.layout.account_groups[0].name, forty_chars);

    // Restoring profile + archive mode + accountGroups + accountTreeOrder and removing accounts cleans all refs.
    let mut mail_with_archive_modes = store.get().unwrap().settings.mail;
    mail_with_archive_modes
        .account_archive_modes
        .insert(a1.to_string(), super::ArchiveMode::Server);
    mail_with_archive_modes
        .account_archive_modes
        .insert(a2.to_string(), super::ArchiveMode::Local);
    store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "mail": mail_with_archive_modes,
                "profiles": {
                    "profiles": [{
                        "id": Uuid::new_v4(),
                        "name": "Mixed",
                        "color": "#2563eb",
                        "accountIds": [a1, a3],
                        "defaultSenderAccountId": a1
                    }]
                },
                "layout": {
                    "accountOrder": [a1, a2, a3],
                    "accountGroups": [
                        { "id": g1, "name": "Work", "color": "#2563eb", "accountIds": [a1] },
                        { "id": g2, "name": "Personal", "color": null, "accountIds": [a2] }
                    ],
                    "accountTreeOrder": [format!("account:{a3}"), format!("group:{g1}"), format!("group:{g2}")]
                }
            }))
            .unwrap(),
        )
        .unwrap();

    let removed_grouped = store
        .remove_account_references(&a1.to_string())
        .unwrap()
        .unwrap();
    assert!(removed_grouped.profiles_changed);
    assert!(removed_grouped.archive_modes_changed);
    assert!(removed_grouped.account_order_changed);
    assert!(removed_grouped.account_groups_changed);
    assert!(
        !removed_grouped
            .snapshot
            .settings
            .mail
            .account_archive_modes
            .contains_key(&a1.to_string())
    );
    assert_eq!(
        removed_grouped
            .snapshot
            .settings
            .mail
            .account_archive_modes
            .get(&a2.to_string()),
        Some(&super::ArchiveMode::Local)
    );
    assert_eq!(
        removed_grouped.snapshot.settings.layout.account_order,
        vec![a2.to_string(), a3.to_string()]
    );
    assert!(
        removed_grouped.snapshot.settings.layout.account_groups[0]
            .account_ids
            .is_empty()
    );
    assert_eq!(
        removed_grouped.snapshot.settings.profiles.profiles[0].account_ids,
        vec![a3]
    );

    let removed_flat = store
        .remove_account_references(&a3.to_string())
        .unwrap()
        .unwrap();
    assert!(removed_flat.account_groups_changed);
    assert_eq!(
        removed_flat.snapshot.settings.layout.account_tree_order,
        vec![format!("group:{g1}"), format!("group:{g2}")]
    );

    // Malformed saved fields recover only the affected field without marking `recovered = true`.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "appearance": { "theme": "dark" },
                "layout": {
                    "accountGroups": "corrupt",
                    "accountTreeOrder": 123
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let recovered = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!recovered.recovered);
    assert_eq!(recovered.settings.appearance.theme, ThemeMode::Dark);
    assert!(recovered.settings.layout.account_groups.is_empty());
    assert!(recovered.settings.layout.account_tree_order.is_empty());

    // Per-element recovery drops only malformed entries while keeping valid sibling groups and tokens.
    let valid_g1 = serde_json::json!({ "id": g1, "name": "Valid One", "color": "#2563eb", "accountIds": [a1] });
    let valid_g2 =
        serde_json::json!({ "id": g2, "name": "Valid Two", "color": null, "accountIds": [a2] });
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "appearance": { "theme": "dark" },
                "layout": {
                    "accountGroups": [
                        valid_g1.clone(),
                        { "id": "not-a-uuid", "name": "Broken" },
                        { "id": g2, "name": "Extra", "unexpectedField": true },
                        valid_g2
                    ],
                    "accountTreeOrder": [
                        format!("account:{a3}"),
                        123,
                        format!("group:{g2}"),
                        "corrupt",
                        format!("group:{g1}")
                    ]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let recovered_partial = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!recovered_partial.recovered);
    assert_eq!(recovered_partial.settings.layout.account_groups.len(), 2);
    assert_eq!(recovered_partial.settings.layout.account_groups[0].id, g1);
    assert_eq!(recovered_partial.settings.layout.account_groups[1].id, g2);
    assert_eq!(
        recovered_partial.settings.layout.account_tree_order,
        vec![
            format!("account:{a3}"),
            format!("group:{g2}"),
            format!("group:{g1}"),
        ]
    );

    // RPC patch path still strictly rejects any malformed array element sentinel.
    let bad_group_err = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": [
                        valid_g1.clone(),
                        { "id": "not-a-uuid", "name": "Broken" }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap_err();
    assert_eq!(bad_group_err.code, ErrorCode::Validation);
    assert_eq!(bad_group_err.field.as_deref(), Some("layout.accountGroups"));
    let bad_order_err = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": [valid_g1],
                    "accountTreeOrder": [format!("group:{g1}"), 123]
                }
            }))
            .unwrap(),
        )
        .unwrap_err();
    assert_eq!(bad_order_err.code, ErrorCode::Validation);
    assert_eq!(
        bad_order_err.field.as_deref(),
        Some("layout.accountTreeOrder")
    );

    // Idempotency boundary: 1 group + 320 ungrouped accounts must be rejected rather than
    // persisting 321 entries that break subsequent unrelated settings saves.
    let overflow_tokens: Vec<String> = (0..320)
        .map(|_| format!("account:{}", Uuid::new_v4()))
        .collect();
    let overflow_err = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": [{ "id": g1, "name": "One", "accountIds": [] }],
                    "accountTreeOrder": overflow_tokens
                }
            }))
            .unwrap(),
        )
        .unwrap_err();
    assert_eq!(overflow_err.code, ErrorCode::Validation);
    assert_eq!(
        overflow_err.field.as_deref(),
        Some("layout.accountTreeOrder")
    );

    // 64 groups + 256 ungrouped accounts (320 total) succeeds and stays idempotent.
    let max_groups: Vec<serde_json::Value> = (0..64)
        .map(|i| serde_json::json!({ "id": Uuid::new_v4(), "name": format!("G{i}"), "accountIds": [] }))
        .collect();
    let max_accounts: Vec<String> = (0..256)
        .map(|_| format!("account:{}", Uuid::new_v4()))
        .collect();
    let max_saved = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": max_groups,
                    "accountTreeOrder": max_accounts
                }
            }))
            .unwrap(),
        )
        .unwrap();
    assert_eq!(max_saved.settings.layout.account_groups.len(), 64);
    assert_eq!(max_saved.settings.layout.account_tree_order.len(), 320);
    // Subsequent unrelated patch must succeed cleanly.
    store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "appearance": { "theme": "dark" }
            }))
            .unwrap(),
        )
        .unwrap();

    // Canonical empty-groups rule: clearing accountGroups clears accountTreeOrder to [].
    let cleared = store
        .patch(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "layout": {
                    "accountGroups": [],
                    "accountTreeOrder": [format!("account:{a1}")]
                }
            }))
            .unwrap(),
        )
        .unwrap();
    assert!(cleared.settings.layout.account_groups.is_empty());
    assert!(cleared.settings.layout.account_tree_order.is_empty());

    // First-wins sanitized() recovery: duplicate member across groups and bad color preserve valid groups.
    fs::write(
        directory.path().join(SETTINGS_FILE_NAME),
        serde_json::json!({
            "version": 1,
            "settings": {
                "layout": {
                    "accountGroups": [
                        { "id": g1, "name": "First", "color": "#2563EB", "accountIds": [a1, a2] },
                        { "id": g2, "name": "Second", "color": "not-hex", "accountIds": [a1, a3] }
                    ],
                    "accountTreeOrder": [format!("group:{g2}"), format!("group:{g1}")]
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let deduped = SettingsStore::open(directory.path())
        .unwrap()
        .get()
        .unwrap();
    assert!(!deduped.recovered);
    assert_eq!(deduped.settings.layout.account_groups.len(), 2);
    assert_eq!(
        deduped.settings.layout.account_groups[0].account_ids,
        vec![a1, a2]
    );
    assert_eq!(deduped.settings.layout.account_groups[1].color, None);
    assert_eq!(
        deduped.settings.layout.account_groups[1].account_ids,
        vec![a3]
    );
    assert_eq!(
        deduped.settings.layout.account_tree_order,
        vec![format!("group:{g2}"), format!("group:{g1}")]
    );
}
