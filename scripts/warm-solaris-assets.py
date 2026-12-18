#!/usr/bin/env python3
"""
Generate warm color-temperature Solaris / NAI OS wallpaper & launcher artwork variants.

Applies a 3-part black-preserving perceptual grade instead of a flat tint:
  1. Black-preserving white-balance shift (5800K Neutral / 5350K Champagne / 4800K Sunset)
  2. Selective cool-hue (cyan/icy-blue) saturation tempering
  3. Champagne-gold highlight illumination & soft specular ribbon bloom

Usage:
  python scripts/warm-solaris-assets.py --preview-dir <dir>
  python scripts/warm-solaris-assets.py --apply
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import shutil

import numpy as np
from PIL import Image, ImageFilter


@dataclass(frozen=True)
class GradePreset:
    name: str
    # Linear/gamma white-balance multipliers applied smoothly above deep blacks
    wb_rgb: tuple[float, float, float]
    # Cool cyan/blue saturation retention (1.0 = unchanged, 0.80 = -20% cyan sat)
    cool_sat_scale: float
    # Existing warm/amber pixel boost
    warm_boost: float
    # Champagne highlight tint on bright specular ridges
    highlight_warmth: float
    # Gaussian bloom strength around bright warm/specular ridges
    bloom_strength: float
    # Subtle global saturation scale
    global_sat: float = 0.97


PRESETS: dict[str, GradePreset] = {
    "neutral": GradePreset(
        name="Neutral Premium (~5800K)",
        wb_rgb=(1.024, 1.006, 0.960),
        cool_sat_scale=0.90,
        warm_boost=0.12,
        highlight_warmth=0.07,
        bloom_strength=0.10,
        global_sat=0.98,
    ),
    "champagne": GradePreset(
        name="Champagne Balanced (~5350K, Default)",
        wb_rgb=(1.048, 1.012, 0.920),
        cool_sat_scale=0.81,
        warm_boost=0.24,
        highlight_warmth=0.14,
        bloom_strength=0.20,
        global_sat=0.97,
    ),
    "sunset": GradePreset(
        name="Sunset Solaris (~4800K)",
        wb_rgb=(1.076, 1.018, 0.872),
        cool_sat_scale=0.72,
        warm_boost=0.36,
        highlight_warmth=0.22,
        bloom_strength=0.30,
        global_sat=0.96,
    ),
    # Gentler grade for vibrant neon wallpapers (#1/#2) so their brand ribbon colors stay clean
    "neon_warm": GradePreset(
        name="Neon Balanced (~5600K)",
        wb_rgb=(1.032, 1.008, 0.945),
        cool_sat_scale=0.86,
        warm_boost=0.10,
        highlight_warmth=0.10,
        bloom_strength=0.12,
        global_sat=0.97,
    ),
}


def smoothstep(edge0: float, edge1: float, x: np.ndarray) -> np.ndarray:
    t = np.clip((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def rgb_to_hsv_np(rgb: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    r, g, b = rgb[..., 0], rgb[..., 1], rgb[..., 2]
    maxc = np.maximum(np.maximum(r, g), b)
    minc = np.minimum(np.minimum(r, g), b)
    v = maxc
    delta = maxc - minc
    s = np.where(maxc > 1e-6, delta / np.maximum(maxc, 1e-6), 0.0)

    h = np.zeros_like(maxc)
    mask = delta > 1e-6
    rc = np.where(mask, (maxc - r) / np.maximum(delta, 1e-6), 0.0)
    gc = np.where(mask, (maxc - g) / np.maximum(delta, 1e-6), 0.0)
    bc = np.where(mask, (maxc - b) / np.maximum(delta, 1e-6), 0.0)

    h = np.where(mask & (r == maxc), bc - gc, h)
    h = np.where(mask & (g == maxc), 2.0 + rc - bc, h)
    h = np.where(mask & (b == maxc), 4.0 + gc - rc, h)
    h = ((h / 6.0) % 1.0) * 360.0
    return h, s, v


def hsv_to_rgb_np(h_deg: np.ndarray, s: np.ndarray, v: np.ndarray) -> np.ndarray:
    h = (h_deg / 60.0) % 6.0
    i = np.floor(h).astype(np.int32)
    f = h - i
    p = v * (1.0 - s)
    q = v * (1.0 - s * f)
    t = v * (1.0 - s * (1.0 - f))

    r = np.select([i == 0, i == 1, i == 2, i == 3, i == 4, i == 5], [v, q, p, p, t, v], default=v)
    g = np.select([i == 0, i == 1, i == 2, i == 3, i == 4, i == 5], [t, v, v, q, p, p], default=v)
    b = np.select([i == 0, i == 1, i == 2, i == 3, i == 4, i == 5], [p, p, t, v, v, q], default=v)
    return np.stack([r, g, b], axis=-1)


def grade_image(img: Image.Image, preset: GradePreset) -> Image.Image:
    has_alpha = img.mode in ("RGBA", "LA")
    alpha = img.getchannel("A") if has_alpha else None
    rgb_img = img.convert("RGB")
    arr = np.asarray(rgb_img, dtype=np.float32) / 255.0

    # Perceptual luminance
    lum = 0.2126 * arr[..., 0] + 0.7152 * arr[..., 1] + 0.0722 * arr[..., 2]

    # 1. Selective cool-hue (165..245 deg) desaturation + existing warm-gold boost
    h, s, v = rgb_to_hsv_np(arr)
    cool_mask = smoothstep(155.0, 185.0, h) * (1.0 - smoothstep(235.0, 260.0, h))
    warm_mask = (
        (smoothstep(18.0, 30.0, h) * (1.0 - smoothstep(50.0, 66.0, h)))
        * smoothstep(0.12, 0.35, s)
        * smoothstep(0.10, 0.40, v)
    )

    s_adj = s * preset.global_sat
    s_adj = s_adj * (1.0 - cool_mask * (1.0 - preset.cool_sat_scale))
    s_adj = np.clip(s_adj + warm_mask * preset.warm_boost * 0.22, 0.0, 1.0)
    v_adj = np.clip(v * (1.0 + warm_mask * preset.warm_boost * 0.28), 0.0, 1.0)
    graded = hsv_to_rgb_np(h, s_adj, v_adj)

    # 2. Black-preserving white balance (keeps deep midnight navy dark, warms midtones & crests)
    wb = np.array(preset.wb_rgb, dtype=np.float32)[None, None, :]
    mid_weight = smoothstep(0.03, 0.22, lum)[..., None]
    effective_wb = 1.0 + (wb - 1.0) * mid_weight
    graded = np.clip(graded * effective_wb, 0.0, 1.0)

    # 3. Champagne highlight warming on bright white/specular ridges (avoids cold medical whites)
    champagne = np.array([1.0, 0.875, 0.675], dtype=np.float32)[None, None, :]
    crest_mask = smoothstep(0.32, 0.86, lum)[..., None]
    graded = graded * (1.0 - crest_mask * preset.highlight_warmth) + champagne * (
        crest_mask * preset.highlight_warmth * np.maximum(lum[..., None], 0.55)
    )

    # 4. Soft champagne-gold light bloom around warm glows & bright ribbon intersections
    bloom_src_weight = np.clip(warm_mask * 0.85 + smoothstep(0.45, 0.92, lum) * 0.45, 0.0, 1.0)
    bloom_rgb = np.clip(graded * bloom_src_weight[..., None] * np.array([1.0, 0.86, 0.60], dtype=np.float32), 0.0, 1.0)
    bloom_pil = Image.fromarray((bloom_rgb * 255.0).astype(np.uint8), mode="RGB")
    radius = max(12, int(round(min(img.size) * 0.018)))
    bloom_blurred = np.asarray(bloom_pil.filter(ImageFilter.GaussianBlur(radius=radius)), dtype=np.float32) / 255.0

    # Screen blend keeps blacks intact while adding luminous champagne light
    bloom_scaled = np.clip(bloom_blurred * preset.bloom_strength, 0.0, 1.0)
    graded = 1.0 - (1.0 - np.clip(graded, 0.0, 1.0)) * (1.0 - bloom_scaled)

    out = Image.fromarray(np.clip(graded * 255.0 + 0.5, 0, 255).astype(np.uint8), mode="RGB")
    if alpha is not None:
        out = out.convert("RGBA")
        out.putalpha(alpha)
    return out


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def ensure_originals_backup(root: Path) -> Path:
    originals_dir = root / "tools" / "solaris-assets" / "originals"
    originals_dir.mkdir(parents=True, exist_ok=True)
    sources = [
        root / "src" / "static" / "installer" / "nai_os_wallpaper_1.png",
        root / "src" / "static" / "installer" / "nai_os_wallpaper_2.png",
        root / "src" / "static" / "installer" / "nai_os_wallpaper_3.png",
        root / "src" / "ui" / "svelte" / "apps-menu" / "public" / "solaris_inspired_midnight_dunes.png",
    ]
    for src in sources:
        dst = originals_dir / src.name
        if not dst.exists() and src.exists():
            shutil.copy2(src, dst)
    return originals_dir


def main() -> None:
    parser = argparse.ArgumentParser(description="Grade NAI OS Solaris wallpapers and launcher backgrounds.")
    parser.add_argument("--preview-dir", type=Path, default=None, help="Write preview PNG variants to this directory.")
    parser.add_argument("--apply", action="store_true", help="Write final warm variants and defaults into src/.")
    args = parser.parse_args()

    root = repo_root()
    originals_dir = ensure_originals_backup(root)

    dunes_src = Image.open(originals_dir / "solaris_inspired_midnight_dunes.png")
    wall3_src = Image.open(originals_dir / "nai_os_wallpaper_3.png")
    wall2_src = Image.open(originals_dir / "nai_os_wallpaper_2.png")
    wall1_src = Image.open(originals_dir / "nai_os_wallpaper_1.png")

    if args.preview_dir:
        args.preview_dir.mkdir(parents=True, exist_ok=True)
        for key in ("neutral", "champagne", "sunset"):
            grade_image(dunes_src, PRESETS[key]).save(args.preview_dir / f"dunes_{key}.png", optimize=True)
            grade_image(wall3_src, PRESETS[key]).save(args.preview_dir / f"wallpaper3_{key}.png", optimize=True)
        grade_image(wall1_src, PRESETS["neon_warm"]).save(args.preview_dir / "wallpaper1_neon_warm.png", optimize=True)
        grade_image(wall2_src, PRESETS["neon_warm"]).save(args.preview_dir / "wallpaper2_neon_warm.png", optimize=True)
        print(f"Wrote previews to {args.preview_dir}")

    if args.apply:
        installer_dir = root / "src" / "static" / "installer"
        launcher_public = root / "src" / "ui" / "svelte" / "apps-menu" / "public"

        # Desktop wallpapers: Champagne Balanced is default (#3), plus Neutral (#4) and Sunset (#5)
        grade_image(wall1_src, PRESETS["neon_warm"]).save(installer_dir / "nai_os_wallpaper_1.png", optimize=True)
        grade_image(wall2_src, PRESETS["neon_warm"]).save(installer_dir / "nai_os_wallpaper_2.png", optimize=True)
        grade_image(wall3_src, PRESETS["champagne"]).save(installer_dir / "nai_os_wallpaper_3.png", optimize=True)
        grade_image(wall3_src, PRESETS["neutral"]).save(installer_dir / "nai_os_wallpaper_4.png", optimize=True)
        grade_image(wall3_src, PRESETS["sunset"]).save(installer_dir / "nai_os_wallpaper_5.png", optimize=True)

        # Launcher backgrounds: Champagne Balanced is default (`solaris`), plus Neutral & Sunset
        grade_image(dunes_src, PRESETS["champagne"]).save(launcher_public / "solaris_inspired_midnight_dunes.png", optimize=True)
        grade_image(dunes_src, PRESETS["neutral"]).save(launcher_public / "solaris_inspired_midnight_dunes_neutral.png", optimize=True)
        grade_image(dunes_src, PRESETS["sunset"]).save(launcher_public / "solaris_inspired_midnight_dunes_sunset.png", optimize=True)
        print("Applied warm Solaris wallpapers and launcher backgrounds.")


if __name__ == "__main__":
    main()
