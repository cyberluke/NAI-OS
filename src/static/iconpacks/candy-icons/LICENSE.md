# License & Attribution — NAI OS bundled icon packs

This file covers every bundled icon pack under `src/static/iconpacks/` (`candy-icons` and all `sweet-*` folder packs).
It lives inside `candy-icons/` because the resource loader scans the direct children of `iconpacks/` as resources, so
loose files must not sit at that level.

The icon packs are ports of community icon themes. They are distributed under the same open-source terms as their
upstream projects. All upstream projects are licensed under the **GNU General Public License v3.0 (GPLv3)**. Please keep
the license text and attribution with any redistribution.

## Upstream sources

| Pack(s)           | Upstream project | Author     | Repo                                        |
| ----------------- | ---------------- | ---------- | ------------------------------------------- |
| `candy-icons`     | Candy Icons      | EliverLara | https://github.com/EliverLara/candy-icons   |
| `sweet-*-folders` | Sweet Folders    | EliverLara | https://github.com/EliverLara/Sweet-folders |

`candy-icons` is a standalone project by EliverLara. The `sweet-<color>-folders` packs are derived from `Sweet-folders`
(EliverLara), a folder-only icon theme.

## What this pack did

- Selected and copied the **scalable** SVG app/type/folder icons relevant to a Windows (NAI OS) user.
- Resolved the upstream repos' freedesktop-style text-reference stubs into standalone, self-contained SVG files so each
  icon renders without depending on sibling files.
- Mapped Linux/BSD icon names (e.g. `firefox.svg`) to Windows application identities (`firefox.exe` filename, UMIDs) and
  file extensions (`.pdf`, `.mp3`, …) so NAI OS can look them up.
- Colours/designs are unchanged from upstream.
- Calculator (`accessories-calculator.svg`), palette (`pinta.svg`), settings (`preferences-system.svg`), file manager
  (`system-file-manager.svg`) and software store (`software-store.svg`) are imported from Candy commit
  `b06767992a46f4c3950e400b7ad55e1cb17c62b7`, `apps/scalable/`. They retain the original artwork and GPLv3 terms;
  Windows application mappings do not imply Microsoft-branded artwork.

## License notice

These assets are adapted from GPLv3-licensed icon themes. If you modify or redistribute them, you must:

1. Keep this attribution to the original authors (EliverLara, erikdubois where applicable).
2. Release your modifications under the GPLv3 (or a compatible license).
3. Include a copy of the GPLv3 license text.

See the upstream repositories for the canonical GPLv3 license text:

- https://github.com/EliverLara/candy-icons/blob/b06767992a46f4c3950e400b7ad55e1cb17c62b7/LICENSE
- https://github.com/EliverLara/Sweet-folders/blob/main/LICENSE
