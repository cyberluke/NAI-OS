use std::path::PathBuf;

use crate::{error::Result, resource::SluResource, state::Theme};

#[tokio::test]
async fn nai_solaris_theme_compiles_and_targets_launcher_and_weg() -> Result<()> {
    let theme = Theme::load(&PathBuf::from(
        "../../src/static/themes/nai-solaris/metadata.yml",
    ))
    .await?;
    assert_eq!(theme.id.as_str(), "@nai/solaris-workstation");
    let combined = theme
        .styles
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(combined.contains("--nai-solaris-gold"));
    assert!(combined.contains(".apps-menu-nav"));
    assert!(combined.contains("n-logo"));
    Ok(())
}

#[tokio::test]
async fn default_theme_compiles_user_menu_styles_cleanly() -> Result<()> {
    let theme = Theme::load(&PathBuf::from(
        "../../src/static/themes/default/metadata.yml",
    ))
    .await?;
    assert_eq!(theme.id.as_str(), "@default/theme");
    let user_menu_css = theme
        .styles
        .get(&crate::resource::WidgetId::from("@seelen/user-menu"))
        .expect("default theme should compile @seelen/user-menu styles");
    assert!(user_menu_css.contains(".user-profile-quick-actions"));
    assert!(user_menu_css.contains(".nai-account-btn-bug"));
    assert!(user_menu_css.contains("repeat(2, minmax(0, 1fr))"));
    assert!(user_menu_css.contains(".nai-account-notice-cta"));
    assert!(user_menu_css.contains("border-radius: 0"));
    assert!(!user_menu_css.contains("border-radius: 14px"));
    assert!(!user_menu_css.contains("border-radius: 999px"));
    Ok(())
}

#[tokio::test]
async fn test_compatibility_with_older_schemas() -> Result<()> {
    Theme::load(&PathBuf::from("./mocks/themes/v2.3.0.yml"))
        .await
        .map_err(|e| format!("v2.3.0: {e}"))?;
    Theme::load(&PathBuf::from("./mocks/themes/v2.3.12.yml"))
        .await
        .map_err(|e| format!("v2.3.12: {e}"))?;
    Ok(())
}
