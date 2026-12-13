//! M3 exit criterion: an invalid config edit keeps the previous config active and reports the
//! error. Also covers keymap and theme files and comment-preserving updates on disk.

use dusk_config::{KeymapProfile, Severity, load, update};

#[test]
fn an_invalid_edit_keeps_the_previous_config() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(&file, "schema_version = 1\n[keymap]\nprofile = \"vim-modal\"\n").unwrap();
    let first = load(dir.path(), None);
    assert!(first.config_exists);
    assert!(!first.has_errors());
    assert_eq!(first.config.keymap.profile, KeymapProfile::VimModal);

    // A typo: the file no longer parses.
    std::fs::write(&file, "schema_version = 1\n[keymap]\nprofile = \"vim-modal\n").unwrap();
    let second = load(dir.path(), Some(&first));
    assert_eq!(second.config, first.config, "the last valid config stays active");
    let error = second.problems.iter().find(|p| p.severity == Severity::Error).expect("an error is reported");
    assert_eq!(error.line, Some(3));
    assert!(error.summary().starts_with("config.toml, line 3:"), "{}", error.summary());

    // A value of the wrong type is rejected the same way.
    std::fs::write(&file, "schema_version = 1\n[keymap]\nprofile = 7\n").unwrap();
    let third = load(dir.path(), Some(&second));
    assert_eq!(third.config, first.config);
    assert!(third.has_errors());

    // Fixing it applies the new value.
    std::fs::write(&file, "schema_version = 1\n[keymap]\nprofile = \"commander-fn\"\n").unwrap();
    let fourth = load(dir.path(), Some(&third));
    assert!(!fourth.has_errors());
    assert_eq!(fourth.config.keymap.profile, KeymapProfile::CommanderFn);
}

#[test]
fn a_broken_theme_keeps_its_previous_version() {
    let dir = tempfile::tempdir().unwrap();
    let themes = dir.path().join("themes");
    std::fs::create_dir_all(&themes).unwrap();
    let file = themes.join("paper.toml");
    std::fs::write(
        &file,
        "schema_version = 1\nname = \"Paper\"\nappearance = \"light\"\n[colors]\naccent = \"#C2410C\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("config.toml"), "schema_version = 1\n[general]\nlight_theme = \"Paper\"\n").unwrap();
    let first = load(dir.path(), None);
    assert_eq!(first.theme(false).name, "Paper");
    assert_eq!(first.theme(false).palette.accent, 0xC2410CFF);
    assert_eq!(first.theme(true).name, "Dusk Dark");

    std::fs::write(&file, "name = \"Paper\"\nappearance = \"sepia\"\n").unwrap();
    let second = load(dir.path(), Some(&first));
    assert!(second.has_errors());
    assert_eq!(second.theme(false), first.theme(false));
}

#[test]
fn missing_files_mean_first_launch_with_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let loaded = load(dir.path(), None);
    assert!(!loaded.config_exists);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.config, dusk_config::Config::default());
}

#[test]
fn updates_create_the_file_from_the_template_and_keep_comments() {
    let dir = tempfile::tempdir().unwrap();
    update(dir.path(), "keymap.profile", "vim-modal".into()).unwrap();
    let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert_eq!(text, dusk_config::TEMPLATE.replace("profile = \"default-macos\"", "profile = \"vim-modal\""));

    let commented = text.replace("[general]\n", "[general]\n# I like my tabs back\n");
    std::fs::write(dir.path().join("config.toml"), &commented).unwrap();
    update(dir.path(), "general.restore_session", false.into()).unwrap();
    let after = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert_eq!(after, commented.replace("restore_session = true", "restore_session = false"));
    let loaded = load(dir.path(), None);
    assert!(!loaded.config.general.restore_session);
}

#[test]
fn watchable_lists_the_folders_that_exist() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("duskc");
    assert!(load(&missing, None).watchable.is_empty());
    std::fs::create_dir(&missing).unwrap();
    assert_eq!(load(&missing, None).watchable, vec![missing.clone()]);
    std::fs::create_dir(missing.join("themes")).unwrap();
    assert_eq!(load(&missing, None).watchable, vec![missing.clone(), missing.join("themes")]);
}
