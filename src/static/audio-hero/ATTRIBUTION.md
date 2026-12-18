# NAI Media Audio — bundled hero product photography

Official product photographs bundled locally for the hardware showcase. Served via Tauri `convertFileSrc` (asset
protocol) — **no runtime network dependency**.

## Files (SHA-256)

| File                                    | SHA-256                                                            |
| --------------------------------------- | ------------------------------------------------------------------ |
| `jbl-xtreme-4.webp` _(flagship — Camo)_ | `CD3B630F85CE00D68DADFCADB09FA1ABBD961464ABBC54BE9E7D6D384EB8FE9D` |
| `jbl-xtreme-4-blue.webp`                | `E41D94506022662B25A848BA6B251524BC177CCD8BCBD9A440D8A50123B8A65F` |
| `jbl-xtreme-4-black.webp`               | `4F166BF3F043D3BB44EA2FAE0DA034FDA4AC0AE835C79D0FA260C13239F1BC39` |
| `jbl-xtreme-4-group.webp`               | `3AB7C5B148A66906CA943A8EE5788DBBA86135C33536602D191D115FF522C3A6` |
| `rme-hdspe-raydat.webp`                 | `B682ED20677C6585A3EDDCC936264E4C393CEEA3A64E58B54E6AEE964D1C98FC` |

## Sources / attribution

- **jbl-xtreme-4.webp — Camo (flagship hero)** — official JBL Xtreme 4 press-kit _Camo_ product photograph served by
  JBL's own media CDN (`d21buns5ku92am.cloudfront.net/68766/images/519916-JBL Xtreme 4 Camo-original-1704370667.jpg`),
  listed on the official JBL Xtreme 4 press release asset page (`https://news.jbl.com/en-DE/assets/232846/`). Resized
  (5120² → 1200²) + re-encoded to WebP locally. © HARMAN International / JBL.
- **jbl-xtreme-4-blue.webp / black / group** — same official JBL press-kit series (Blue `519917`, Black `519915`, Group
  `519914`), re-encoded to WebP.
- **rme-hdspe-raydat.webp** — official RME HDSPe RayDAT PCIe board photograph from RME's official distributor product
  page (rme-usa.com). Re-encoded to WebP locally. © RME / Synthax (RME distributor).

These are first-party vendor product shots used to identify the user's hardware in the launcher. They remain the
property of their respective owners; the files are bundled verbatim (re-encoded only) and attributed.

## Pipeline

Source originals were fetched once from the JBL press CDN / RME distributor, resized to ≤1600px (Camo: 5120² → 1200²),
re-encoded to WebP with ImageMagick (`magick <src> -resize 'WxH>' -strip -quality <q> <out>.webp`), then the multi-MB
originals were removed so only the optimized heroes ship.
