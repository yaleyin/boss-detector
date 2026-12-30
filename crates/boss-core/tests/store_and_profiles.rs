//! Storage, profile and naming tests that do not need ONNX models or a camera.
use boss_core::*;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("boss-core-test-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_profile(name: &str) -> Profile {
    let mut p = Profile::new(name, 1_000);
    p.embeddings.push(vec![0.1f32; 512]);
    p.embeddings.push(vec![0.2f32; 512]);
    p.thumbnail_jpeg = Some(vec![0xFF, 0xD8, 0xFF, 0xD9]);
    p
}

#[test]
fn dpapi_roundtrip_and_tamper_rejection() {
    let plain = b"boss-core secret payload \x00\x01\x02";
    let blob = dpapi_protect(plain).unwrap();
    assert_ne!(blob.as_slice(), plain.as_slice(), "ciphertext must differ from plaintext");
    assert!(!blob.windows(plain.len()).any(|w| w == plain.as_slice()), "plaintext must not appear in the blob");
    let out = dpapi_unprotect(&blob).unwrap();
    assert_eq!(out.as_slice(), plain.as_slice());
    // Tampering is detected by DPAPI (integrity check).
    let mut bad = blob.clone();
    let n = bad.len();
    bad[n / 2] ^= 0xFF;
    assert!(dpapi_unprotect(&bad).is_err());
    assert!(dpapi_unprotect(b"short").is_err());
}

#[test]
fn profile_store_roundtrip_list_atomic_replace_and_delete() {
    let dir = temp_dir("store");
    let store = ProfileStore::new(&dir);
    let mut p = sample_profile("张三");
    store.save(&p).unwrap();

    // Encrypted on disk: neither the name nor embeddings appear in clear text.
    let raw = std::fs::read(store.profile_path(&p.id).unwrap()).unwrap();
    assert!(!raw.windows("张三".len()).any(|w| w == "张三".as_bytes()), "name must not be stored in clear");
    assert!(!raw.windows(20).any(|w| w == b"\"embeddings\":[0.1".as_slice()), "embeddings must not be stored in clear");
    // No temporary files left behind.
    let leftovers: Vec<_> = std::fs::read_dir(store.profiles_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    let loaded = store.load(&p.id).unwrap();
    assert_eq!(loaded, p);
    let list = store.list();
    assert_eq!(list.profiles.len(), 1);
    assert!(list.corrupt.is_empty());
    assert_eq!(list.profiles[0].name, "张三");
    assert_eq!(list.profiles[0].photo_count, 2);
    assert_eq!(list.profiles[0].thumbnail_jpeg, p.thumbnail_jpeg);

    // Atomic replace: saving again updates the content in place.
    p.name = "李四".into();
    p.embeddings.push(vec![0.3f32; 512]);
    store.save(&p).unwrap();
    let loaded = store.load(&p.id).unwrap();
    assert_eq!(loaded.name, "李四");
    assert_eq!(loaded.photo_count(), 3);
    let list = store.list();
    assert_eq!(list.profiles.len(), 1);
    assert_eq!(list.profiles[0].name, "李四");

    // Name lookups used by the learning wizard.
    assert!(store.name_taken(" 李四 ", None));
    assert!(!store.name_taken("李四", Some(&p.id)));
    assert_eq!(store.existing_names(), vec!["李四".to_string()]);

    // Delete removes the data; deleting again reports not found.
    store.delete(&p.id).unwrap();
    assert!(!store.profile_path(&p.id).unwrap().exists());
    assert!(matches!(store.load(&p.id), Err(CoreError::ProfileNotFound { .. })));
    assert!(matches!(store.delete(&p.id), Err(CoreError::ProfileNotFound { .. })));
    assert!(store.list().profiles.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_profile_is_reported_not_fatal_and_can_be_deleted() {
    let dir = temp_dir("corrupt");
    let store = ProfileStore::new(&dir);
    let good = sample_profile("Good");
    store.save(&good).unwrap();
    // 1) not a DPAPI blob at all
    std::fs::write(store.profiles_dir().join("broken.bin"), b"this is not a dpapi blob").unwrap();
    // 2) valid DPAPI blob but invalid profile JSON
    std::fs::write(store.profiles_dir().join("badjson.bin"), dpapi_protect(b"{not json").unwrap()).unwrap();
    // 3) valid DPAPI blob + JSON but unsupported version
    let old = serde_json::json!({"version": 999, "profile": good});
    std::fs::write(
        store.profiles_dir().join("oldver.bin"),
        dpapi_protect(serde_json::to_string(&old).unwrap().as_bytes()).unwrap(),
    )
    .unwrap();
    // Non-profile files are ignored.
    std::fs::write(store.profiles_dir().join("notes.txt"), b"ignore me").unwrap();

    let list = store.list();
    assert_eq!(list.profiles.len(), 1, "good profile still listed: {list:?}");
    assert_eq!(list.profiles[0].name, "Good");
    assert_eq!(list.corrupt.len(), 3, "corrupt entries reported: {list:?}");
    for id in ["broken", "badjson", "oldver"] {
        assert!(list.corrupt.iter().any(|c| c.id == id && !c.detail.is_empty()), "{id} in {list:?}");
        match store.load(id) {
            Err(CoreError::CorruptProfile { id: got, .. }) => assert_eq!(got, id),
            other => panic!("expected CorruptProfile for {id}, got {other:?}"),
        }
    }
    // Reset path: the UI can delete corrupt files by id and the store recovers.
    for id in ["broken", "badjson", "oldver"] {
        store.delete(id).unwrap();
    }
    let list = store.list();
    assert!(list.corrupt.is_empty());
    assert_eq!(list.profiles.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn profile_ids_cannot_escape_the_data_directory() {
    let dir = temp_dir("ids");
    let store = ProfileStore::new(&dir);
    let mut p = sample_profile("Escape");
    p.id = "../outside".into();
    assert!(matches!(store.save(&p), Err(CoreError::InvalidProfileId { .. })));
    assert!(matches!(store.load("../outside"), Err(CoreError::InvalidProfileId { .. })));
    assert!(matches!(store.delete("..\\outside"), Err(CoreError::InvalidProfileId { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_defaults_roundtrip_and_corruption() {
    let dir = temp_dir("settings");
    let store = SettingsStore::new(&dir);
    let defaults = store.load().unwrap();
    assert_eq!(defaults, Settings::default());
    assert!(defaults.sound_enabled);
    assert_eq!(defaults.sensitivity, Sensitivity::Balanced);
    assert!(!defaults.autostart);

    let custom = Settings { sound_enabled: false, sensitivity: Sensitivity::Strict, autostart: true, ..Settings::default() };
    store.save(&custom).unwrap();
    assert_eq!(store.load().unwrap(), custom);
    let text = std::fs::read_to_string(store.path()).unwrap();
    assert!(text.contains("\"sensitivity\": \"strict\""), "human-readable JSON: {text}");
    // Unknown fields are ignored, missing fields take defaults.
    std::fs::write(store.path(), br#"{"sound_enabled": false, "future_field": 1}"#).unwrap();
    let partial = store.load().unwrap();
    assert!(!partial.sound_enabled);
    assert_eq!(partial.sensitivity, Sensitivity::Balanced);
    assert!(!partial.autostart);
    // Damaged JSON is reported, not silently reset.
    std::fs::write(store.path(), b"{ broken").unwrap();
    assert!(matches!(store.load(), Err(CoreError::Settings { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn integration_name_validation_uses_store_names() {
    let dir = temp_dir("names");
    let store = ProfileStore::new(&dir);
    store.save(&sample_profile("Boss")).unwrap();
    let existing = store.existing_names();
    assert_eq!(validate_name("  Boss  ", &existing, None).unwrap_err().kind(), "duplicate_name");
    assert_eq!(validate_name("New Name", &existing, None).unwrap(), "New Name");
    assert!(matches!(validate_name("   ", &existing, None), Err(CoreError::NameEmpty)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_timing_defaults_and_roundtrip() {
    let d = Settings::default();
    assert_eq!((d.leave_cooldown_secs, d.confirm_window_ms, d.scan_duration_secs), (30, 1000, 5));
    assert_eq!(
        (d.active_exit_after_secs, d.deep_idle_after_secs, d.heartbeat_secs, d.popup_auto_close_secs),
        (3, 300, 45, 10)
    );
    let dir = temp_dir("settings-timing");
    let store = SettingsStore::new(&dir);
    let custom = Settings {
        leave_cooldown_secs: 60,
        confirm_window_ms: 1500,
        scan_duration_secs: 8,
        active_exit_after_secs: 10,
        deep_idle_after_secs: 600,
        heartbeat_secs: 30,
        popup_auto_close_secs: 20,
        ..Settings::default()
    };
    store.save(&custom).unwrap();
    assert_eq!(store.load().unwrap(), custom, "all seven timing fields round-trip");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn legacy_settings_json_without_timing_fields_uses_defaults() {
    let dir = temp_dir("settings-legacy");
    let store = SettingsStore::new(&dir);
    std::fs::write(
        store.path(),
        br#"{"sound_enabled": false, "sensitivity": "strict", "autostart": true}"#,
    )
    .unwrap();
    let s = store.load().unwrap();
    assert!(!s.sound_enabled);
    assert_eq!(s.sensitivity, Sensitivity::Strict);
    assert!(s.autostart);
    // Missing timing fields fall back to defaults (serde(default)).
    assert_eq!(s.leave_cooldown_secs, 30);
    assert_eq!(s.confirm_window_ms, 1000);
    assert_eq!(s.scan_duration_secs, 5);
    assert_eq!(s.active_exit_after_secs, 3);
    assert_eq!(s.deep_idle_after_secs, 300);
    assert_eq!(s.heartbeat_secs, 45);
    assert_eq!(s.popup_auto_close_secs, 10);
    assert_eq!(
        s,
        Settings { sound_enabled: false, sensitivity: Sensitivity::Strict, autostart: true, ..Settings::default() }
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_engine_tuning_and_match_config_mapping() {
    let base = EngineTuning::default();
    let mbase = MatchConfig::default();

    // Defaults map to the production timing values and touch nothing else.
    let s = Settings::default();
    let t = s.engine_tuning();
    assert_eq!(t.scan_duration_ms, 5_000);
    assert_eq!(t.active_exit_after_ms, 3_000);
    assert_eq!(t.deep_idle_enter_after_ms, 300_000);
    assert_eq!(t.heartbeat_ms, 45_000);
    assert_eq!(t.idle_fps, base.idle_fps);
    assert_eq!(t.deep_idle_fps, base.deep_idle_fps);
    assert_eq!(t.active_capture_fps, base.active_capture_fps);
    assert_eq!(t.inference_fps, base.inference_fps);
    assert_eq!(t.frame_wait_ms, base.frame_wait_ms);
    assert_eq!(t.stall_timeout_ms, base.stall_timeout_ms);
    assert_eq!(t.reconnect_backoff_ms, base.reconnect_backoff_ms);
    assert_eq!(t.unload_recognizer_in_deep_idle, base.unload_recognizer_in_deep_idle);
    assert_eq!(t.det_size, base.det_size);
    assert_eq!(t.intra_threads, base.intra_threads);
    let mc = s.match_config();
    assert_eq!(mc.leave_cooldown_ms, 30_000);
    assert_eq!(mc.confirm_window_ms, 1_000);
    assert_eq!(mc.strict, mbase.strict);
    assert_eq!(mc.balanced, mbase.balanced);
    assert_eq!(mc.loose, mbase.loose);
    assert_eq!(mc.single_frame_high, mbase.single_frame_high);
    assert_eq!(mc.confirm_hits, 2);
    assert_eq!(mc.min_face_px, mbase.min_face_px);
    assert_eq!(mc.det_score_thresh, mbase.det_score_thresh);
    assert_eq!(mc.nms_thresh, mbase.nms_thresh);

    // Custom in-range values.
    let s = Settings {
        leave_cooldown_secs: 60,
        confirm_window_ms: 1500,
        scan_duration_secs: 8,
        active_exit_after_secs: 10,
        deep_idle_after_secs: 600,
        heartbeat_secs: 30,
        ..Settings::default()
    };
    let t = s.engine_tuning();
    assert_eq!((t.scan_duration_ms, t.active_exit_after_ms), (8_000, 10_000));
    assert_eq!((t.deep_idle_enter_after_ms, t.heartbeat_ms), (600_000, 30_000));
    let mc = s.match_config();
    assert_eq!((mc.leave_cooldown_ms, mc.confirm_window_ms), (60_000, 1_500));

    // Lower clamps.
    let s = Settings {
        leave_cooldown_secs: 0,
        confirm_window_ms: 0,
        scan_duration_secs: 0,
        active_exit_after_secs: 0,
        deep_idle_after_secs: 0,
        heartbeat_secs: 0,
        popup_auto_close_secs: 0,
        ..Settings::default()
    };
    let t = s.engine_tuning();
    assert_eq!((t.scan_duration_ms, t.active_exit_after_ms), (1_000, 1_000));
    assert_eq!((t.deep_idle_enter_after_ms, t.heartbeat_ms), (30_000, 5_000));
    let mc = s.match_config();
    assert_eq!((mc.leave_cooldown_ms, mc.confirm_window_ms), (5_000, 300));

    // Upper clamps.
    let s = Settings {
        leave_cooldown_secs: 999,
        confirm_window_ms: 99_999,
        scan_duration_secs: 999,
        active_exit_after_secs: 999,
        deep_idle_after_secs: 9_999,
        heartbeat_secs: 999,
        ..Settings::default()
    };
    let t = s.engine_tuning();
    assert_eq!((t.scan_duration_ms, t.active_exit_after_ms), (30_000, 60_000));
    assert_eq!(t.heartbeat_ms, 180_000);
    let mc = s.match_config();
    assert_eq!(mc.leave_cooldown_ms, 300_000);
    assert_eq!(mc.confirm_window_ms, 3_000);

    // deep_idle must stay strictly greater than active_exit (protected by +1 s when the user picks
    // active_exit 60 s and deep_idle 30 s).
    let s = Settings { active_exit_after_secs: 60, deep_idle_after_secs: 30, ..Settings::default() };
    let t = s.engine_tuning();
    assert_eq!(t.active_exit_after_ms, 60_000);
    assert!(t.deep_idle_enter_after_ms > t.active_exit_after_ms);
    assert_eq!(t.deep_idle_enter_after_ms, 61_000);
}

#[test]
fn settings_language_defaults_and_serde_roundtrip() {
    // Default is System (follow the OS/UI language), serialized as lowercase "system"/"zh"/"en".
    let d = Settings::default();
    assert_eq!(d.language, LanguagePref::System);
    assert_eq!(LanguagePref::default(), LanguagePref::System);
    let json = serde_json::to_string(&d).unwrap();
    assert!(json.contains("\"language\":\"system\""), "lowercase system: {json}");
    assert_eq!(serde_json::to_string(&LanguagePref::Zh).unwrap(), "\"zh\"");
    assert_eq!(serde_json::to_string(&LanguagePref::En).unwrap(), "\"en\"");
    assert_eq!(serde_json::to_string(&LanguagePref::System).unwrap(), "\"system\"");
    for (pref, text) in [(LanguagePref::Zh, "zh"), (LanguagePref::En, "en"), (LanguagePref::System, "system")] {
        let s = Settings { language: pref, ..Settings::default() };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(&format!("\"language\":\"{text}\"")), "{json}");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.language, pref);
    }
}

#[test]
fn settings_language_is_lenient_for_legacy_unknown_and_null_values() {
    let dir = temp_dir("settings-language");
    let store = SettingsStore::new(&dir);
    // A legacy settings.json without `language` (and without the timing fields) loads as System; the other
    // fields are preserved.
    std::fs::write(
        store.path(),
        br#"{"sound_enabled": false, "sensitivity": "strict", "autostart": true, "leave_cooldown_secs": 12}"#,
    )
    .unwrap();
    let s = store.load().unwrap();
    assert_eq!(s.language, LanguagePref::System);
    assert!(!s.sound_enabled);
    assert_eq!(s.sensitivity, Sensitivity::Strict);
    assert!(s.autostart);
    assert_eq!(s.leave_cooldown_secs, 12);
    assert_eq!(s.confirm_window_ms, 1000);
    // Unknown strings, null and non-string JSON values fall back to System without failing the load, and
    // the rest of the settings survive.
    let cases = [
        (r#"{"language": "fr", "sound_enabled": false}"#, LanguagePref::System),
        (r#"{"language": "", "sound_enabled": false}"#, LanguagePref::System),
        (r#"{"language": "zh", "sound_enabled": false}"#, LanguagePref::Zh),
        (r#"{"language": "en", "sound_enabled": false}"#, LanguagePref::En),
        (r#"{"language": "ZH", "sound_enabled": false}"#, LanguagePref::Zh),
        (r#"{"language": null, "sound_enabled": false}"#, LanguagePref::System),
        (r#"{"language": 42, "sound_enabled": false}"#, LanguagePref::System),
        (r#"{"language": ["zh"], "sound_enabled": false}"#, LanguagePref::System),
        (r#"{"language": {"pref": "en"}, "sound_enabled": false}"#, LanguagePref::System),
    ];
    for (raw, expected) in cases {
        std::fs::write(store.path(), raw).unwrap();
        let loaded = store.load().unwrap_or_else(|e| panic!("{raw} should not fail: {e}"));
        assert!(!loaded.sound_enabled, "other fields survive: {raw}");
        assert_eq!(loaded.language, expected, "{raw}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_language_persists_across_save_and_reload() {
    let dir = temp_dir("settings-language-roundtrip");
    let store = SettingsStore::new(&dir);
    let en = Settings { language: LanguagePref::En, sound_enabled: false, ..Settings::default() };
    store.save(&en).unwrap();
    assert_eq!(store.load().unwrap(), en, "en round-trips through settings.json");
    let text = std::fs::read_to_string(store.path()).unwrap();
    assert!(text.contains("\"language\": \"en\""), "human-readable JSON: {text}");
    let zh = Settings { language: LanguagePref::Zh, ..en };
    store.save(&zh).unwrap();
    assert_eq!(store.load().unwrap(), zh, "zh round-trips through settings.json");
    let sys = Settings { language: LanguagePref::System, ..zh };
    store.save(&sys).unwrap();
    assert_eq!(store.load().unwrap().language, LanguagePref::System, "system round-trips");
    // A saved Settings can also be parsed directly as JSON and keeps its language.
    let direct: Settings = serde_json::from_str(&serde_json::to_string(&en).unwrap()).unwrap();
    assert_eq!(direct.language, LanguagePref::En);
    let _ = std::fs::remove_dir_all(&dir);
}
