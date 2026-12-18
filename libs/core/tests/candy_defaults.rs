use seelen_core::state::Settings;

#[test]
fn candy_and_rainbow_are_selected_on_fresh_and_legacy_default_installs() {
    let defaults = Settings::default();
    assert_eq!(
        defaults
            .active_icon_packs
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "@system/icon-pack",
            "@seelen/candy-icons",
            "@seelen/sweet-rainbow-folders"
        ]
    );
    // legacy pre-candy install: both packs join the stack
    let mut legacy: Settings =
        serde_json::from_value(serde_json::json!({"activeIconPacks":["@system/icon-pack"]}))
            .unwrap();
    assert_eq!(legacy.icon_pack_defaults_version, 0);
    legacy.migrate().unwrap();
    assert_eq!(legacy.active_icon_packs, defaults.active_icon_packs);
    legacy.migrate().unwrap();
    assert_eq!(legacy.active_icon_packs, defaults.active_icon_packs);

    // v1 install that kept the candy default: rainbow is appended
    let mut v1: Settings = serde_json::from_value(serde_json::json!({
        "activeIconPacks": ["@system/icon-pack", "@seelen/candy-icons"],
        "iconPackDefaultsVersion": 1,
    }))
    .unwrap();
    v1.migrate().unwrap();
    assert_eq!(v1.active_icon_packs, defaults.active_icon_packs);
}

#[test]
fn candy_migration_preserves_custom_selection_and_later_opt_out() {
    let mut custom: Settings = serde_json::from_value(
        serde_json::json!({"activeIconPacks":["@system/icon-pack","@user/custom"]}),
    )
    .unwrap();
    custom.migrate().unwrap();
    assert_eq!(custom.active_icon_packs.len(), 2);
    assert_eq!(custom.active_icon_packs[1].as_str(), "@user/custom");
    let opted_out = Settings {
        active_icon_packs: vec!["@system/icon-pack".into()],
        ..Settings::default()
    };
    let mut reloaded: Settings =
        serde_json::from_value(serde_json::to_value(opted_out).unwrap()).unwrap();
    reloaded.migrate().unwrap();
    reloaded.sanitize().unwrap();
    assert_eq!(reloaded.active_icon_packs.len(), 1);
}
