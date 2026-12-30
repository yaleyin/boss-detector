//! `BOSS_DETECTOR_DATA_DIR` override and default directory resolution (own process to avoid env races).
use boss_core::*;

#[test]
fn data_dir_resolution_and_env_override() {
    std::env::remove_var("BOSS_DETECTOR_DATA_DIR");
    let default = data_dir().unwrap();
    assert_eq!(default.file_name().and_then(|s| s.to_str()), Some("BossDetector"));
    #[cfg(windows)]
    {
        let local = std::env::var("LOCALAPPDATA").unwrap();
        assert_eq!(default, std::path::PathBuf::from(local).join("BossDetector"));
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("boss-core-datadir-{}-{nanos}", std::process::id()));
    std::env::set_var("BOSS_DETECTOR_DATA_DIR", &tmp);
    assert_eq!(data_dir().unwrap(), tmp);
    // Default stores follow the override.
    let profiles = ProfileStore::open_default().unwrap();
    let p = Profile::new("EnvTest", 1);
    profiles.save(&p).unwrap();
    assert!(tmp.join("profiles").join(format!("{}.bin", p.id)).is_file());
    let settings = SettingsStore::open_default().unwrap();
    settings.save(&Settings::default()).unwrap();
    assert!(tmp.join("settings.json").is_file());
    // Whitespace-only override is ignored (falls back to LOCALAPPDATA).
    std::env::set_var("BOSS_DETECTOR_DATA_DIR", "   ");
    assert_eq!(data_dir().unwrap(), default);
    std::env::remove_var("BOSS_DETECTOR_DATA_DIR");
    let _ = std::fs::remove_dir_all(&tmp);
}
