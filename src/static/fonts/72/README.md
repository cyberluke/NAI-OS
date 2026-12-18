# SAP "72" Font Family

The `72` font family (and `72 Mono`) used as the NAI OS default UI font.

- **Source:** SAP's official distribution of the 72 typeface (used across SAP Fiori and SAP S/4HANA), free download from
  SAP's official site.
- **License:** Apache License 2.0 — see [LICENSE](./LICENSE). Free for commercial use, modification, and redistribution,
  provided the license text and attribution notices are retained.

## Bundled files

| File                 | Family / style  |
| -------------------- | --------------- |
| `72-Regular.ttf`     | 72 Regular      |
| `72-Bold.ttf`        | 72 Bold         |
| `72-Italic.ttf`      | 72 Italic       |
| `72-BoldItalic.ttf`  | 72 Bold Italic  |
| `72-Light.ttf`       | 72 Light        |
| `72-Semibold.ttf`    | 72 Semibold     |
| `72-Black.ttf`       | 72 Black        |
| `72Mono-Regular.ttf` | 72 Mono Regular |
| `72Mono-Bold.ttf`    | 72 Mono Bold    |

## How it is used

- **Installer:** the files under this directory are bundled into the NSIS installer (`src/static/` → `static/` resource
  mapping in `tauri.conf.json`) and registered into the Windows font store by `src/static/installer/install-72-font.ps1`
  (machine-wide when elevated, per-user fallback otherwise).
- **Core widgets:** `libs/core/styles/reset.css` and `src/ui/vanilla/third_party/reset.css` set the base font stack
  `"72", "SAP 72", "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`.
- **File cabinet widget:** `src/static/themes/default/styles/file-cabinet.scss`.
- **Files app (WinUI fork):** `Constants.Appearance.NAIDefaultFont` returns `"72"`;
  `AppearanceSettingsService.AppThemeFontFamily` defaults to it.
- **NAI Apps menu:** `--nai-font-*` variables in `src/static/themes/default/styles/apps-menu.scss` already used the
  `"72", "SAP 72", "Segoe UI"` stack.
