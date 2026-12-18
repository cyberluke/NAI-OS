// NAI Lattice: a discoverable toolbar control, not a hidden generic icon.
// Renders the CTO's designated artwork (lattice.png) as a square toolbar icon,
// sized to the configured item size. The action opens the per-user localhost
// fabric dashboard.
//
// Icon source: the fabric host serves the identical lattice artwork at
// http://127.0.0.1:8787/lattice/icon (200 image/png). Loading it as a plain
// `url` works in any webview and avoids NAI OS's embedded-asset branch, which
// rejected a `/static/plugins/.../lattice.png` raw URL with "asset not found"
// (the toolbar's Image must NOT route asset-localhost paths through
// convertFileSrc unless given an absolute filesystem path).
const LATTICE_IMG = "http://127.0.0.1:8787/lattice/icon";
return Group({
  style: {
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    width: "var(--config-item-size)",
    height: "var(--config-item-size)",
  },
  content: [
    Image({
      url: LATTICE_IMG,
    }),
  ],
});
