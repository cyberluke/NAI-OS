use serde::{Deserialize, Serialize};

/// One searchable item in the shared lexical kernel inventory.
///
/// Fields stay distinct: the kernel scores the localized primary label,
/// secondary aliases, filename/stem, initials and descriptive text
/// separately so primary-label precedence survives ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct NaiLocalSearchItem {
    pub id: String,
    /// Context grouping tag (e.g. 0 = apps, 1 = documents). Ordering is
    /// group ascending before lexical quality.
    pub group: u8,
    pub primary: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub initials: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// A validated optional semantic hit for fusion. `id` must exist in the
/// searched inventory; unknown ids are dropped by the kernel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct NaiLocalSemanticHit {
    pub id: String,
    pub score: f64,
}

/// One deterministic result returned by the shared lexical kernel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), derive(ts_rs::TS))]
#[cfg_attr(all(feature = "gen-binds", not(feature = "salvo")), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct NaiLocalSearchResult {
    pub id: String,
    pub score: i32,
    pub group: u8,
    /// "primary" | "alias" | "filename" | "initials" | "description"
    pub kind: String,
}
