<div align="center">

<img src="src/static/icons/logo_nai_wordmark.png" alt="NAI OS" width="260">

# NAI OS

**Business class. No boarding pass required.**

*Microsoft ships Copilot+ and Aion in February 2027. NAI OS ships it TODAY — December 2026 — open source.*

[Releases](https://github.com/cyberluke/NAI-OS/releases) · [Source](https://github.com/cyberluke/NAI-OS) · [Beehive OSS](https://github.com/cyberluke/beehive-oss) · [NAI Lattice](https://github.com/cyberluke/NAI-Lattice) · [NAI Files](https://github.com/cyberluke/NAI-Files) · [NAI Office](https://github.com/cyberluke/NAI-OFFICE) · [Enterprise](#enterprise) · [Donate](https://revolut.me/lukalita) · [License](LICENSE)

</div>

![NAI OS desktop with top toolbar, Weg dock, and N-Pilot](assets/screenshots/nai-os-desktop.jpg)

**Ask from your dock. Explicit screen Vision. Local Aion. Agentic apps.** No Copilot+ laptop or Feb 2027 waitlist. **NAI OS** ships today on **Windows 11**, with **Beehive OSS, LUSI, and NAI Lattice** tested on **Linux** and full **Linux & Ubuntu** support in active development.

Built in Rust, Tauri 2, and Svelte (`AGPL-3.0-or-later`) from early roots in [Seelen UI](https://github.com/eythaann/Seelen-UI) via a massive rewrite into an independent shell, it unifies taskbar, launcher, and window manager in one fast desktop.

---

## Why NAI OS changes the game

### 1. Their Aion is in the garage. Ours is ready to race.

We took Microsoft's best local model family (**Aion**) and shipped Copilot+-class features **3 months early** by fixing what held the preview back:

- **Fixed KV-cache & NPU crashes:** Microsoft's preview lacked KV-cache acceleration and crashed in long context on NPUs like 13-TOPS Arrow Lake (Core Ultra 9 285K). We fixed KV-cache persistence, tuned HDR, and unlocked Aion across **every** NPU, GPU, and CPU.
- **Credited by Intel ([`#37573`](https://github.com/openvinotoolkit/openvino/issues/37573) / [`PR #37712`](https://github.com/openvinotoolkit/openvino/pull/37712#issuecomment-5664970807)):** `@cyberluke` bisected **1,586** ops, verified inputs, and isolated a minimal Qwen3-VL GPU compiler reproducer — confirmed and credited by Intel on Sept 14:

![Intel OpenVINO PR #37712 credit for #37573](assets/screenshots/openvino-37712-credit.png)

### 2. Beehive OSS — 14-year-old PCs at real-time speed

![Beehive performance on 2012 AMD Opteron](assets/screenshots/beehive-performance.svg)

<div align="center"><img src="assets/screenshots/beehive-hero.png" alt="CyberLuke's Beehive" width="220"></div>

Powers local GGUF inference in **LUSI** & **NAI Navigator** ([`cyberluke/beehive-oss`](https://github.com/cyberluke/beehive-oss), `MIT`):

| `30.97 tok/s` | `+1,339%` | `73%–85%` | `-97.5%` | `0` |
|:---:|:---:|:---:|:---:|:---:|
| **2012 Opteron CPU** (0 GPU) | **Peak speedup** (`14.39×`) | **Smaller KV** (32K on 8 GB) | **Lower wait** (`547 ms`) | **Upgrades** |

- **Hardware you own:** Tested from a **2012 Dual Opteron** and **2016 8 GB Dell** to **RTX 4090 / Core Ultra 9 285K**.
- **EU sustainability:** Extends PC lifespans instead of generating e-waste for an NPU sticker.
- **Benchmarks:** [Full measured tables in `cyberluke/beehive-oss`](https://github.com/cyberluke/beehive-oss).

### 3. LUSI — Unified local, hybrid & enterprise AI gateway

![LUSI — Local Unified Sassy Inference](assets/screenshots/lusi-banner.png)

Built with **Enterprise Integration Patterns (EIP)** and clean design patterns, **LUSI** delivers SAP-style provisioning and **local ↔ hybrid ↔ cloud** switching via one unified API (Win & Linux-tested): **Chat, Vision (Florence-2), STT (Whisper), TTS (Supertonic 3), OCR, and Embeddings (Qwen3)** across **Beehive OSS**, **Microsoft Foundry Local AI**, **SAP AI**, **Amazon AWS**, **Google Cloud**, and **Microsoft Azure**. *One machine. Every modality. Zero attitude problems.*

### 4. N-Pilot, AI Apps & Agentic Apps — AI inside your engineering tools

- **N-Pilot:** Dock flyout for chat, voice, explicit Vision, OS controls, and honest route labels (`local`, `Kelvin`, opt-in `cloud`).
- **AI Apps (`Ctrl+K`):** Install, launch, and update standalone AI apps/PWAs alongside semantic search (`apps:`, `files:`, `web:`).
- **Agentic Apps — our biggest differentiator:** Unlike standalone AI Apps, **Agentic Apps** wire real CAD/EDA/3D tools for AI. One **Install + Enable AI** click installs the app, registers its **MCP server**, and connects **N-Pilot** directly inside **Siemens NX**, **SOLIDWORKS**, **Autodesk Fusion**, **AutoCAD**, **CATIA V5**, **Altium Designer**, **KiCad**, **Blender**, **OpenSCAD**, **Rhino + Grasshopper**, **PrusaSlicer**, **OrcaSlicer**, and **ComfyUI**.

**Europe’s engineers design cars, machines and power plants. Now AI can use their tools too.**

Open **Agentic Apps** in the **NAI OS** Start menu. Pick Siemens NX, SOLIDWORKS or Autodesk Fusion. Click **Enable AI**. Now N-Pilot can work in your design app.

Imagine you run a CNC shop. A customer orders **200 metal plates, each with a different name**. Give N-Pilot the spreadsheet and say, *“Make one design for each name. Show me all 200.”* Your machinist opens the designs, edits, and checks them before engraving. From a two-person workshop to a car factory, teams hand repeat work to AI and review results in tools they know — [NAI OS — built in Europe, open source on GitHub](https://github.com/cyberluke/NAI-OS/tree/nai).

![NAI Start AI Apps](assets/screenshots/nai-os-ai-apps.jpg)
![NAI Start Agentic Apps](assets/screenshots/nai-os-agentic-apps.jpg)
![Agentic Apps CAD & EDA catalog](assets/screenshots/nai-os-agentic-apps-cad.jpg)

### 5. NAI Lattice — Bloomberg-density terminal, OpenFin FDC3 & CQRS lake

**[NAI Lattice](https://github.com/cyberluke/NAI-Lattice)** (`MIT OR Apache-2.0`, Win & Linux) pairs **Bloomberg-terminal density** with **first-class OpenFin FDC3 integration** (synchronized context across trading, research, and agentic apps), a BLAKE3 SurrealKV ledger (**~68× faster** queries), SSE telemetry, and Host/GPU metrics.

![NAI Lattice observability](assets/screenshots/nai-lattice-view.png)
![NAI Lattice Markets & NAI SIGNAL (demo data)](assets/screenshots/nai-lattice-markets.png)

### 6. NAI Files — Media-first explorer with NAI Media Lab

**[NAI Files](https://github.com/cyberluke/NAI-Files)** combines WinUI 3 with **Pulse** (media cards, trim, waveforms, agent specs), **NAI Media Lab** (46 local FFmpeg 9 tools), OCR, and **Lattice + LUSI** search.

![NAI Files Pulse](assets/screenshots/nai-files-pulse.webp)

### 7. Dark Mode, HDR, Samsung QLED & eye comfort

Tuned for **Dark Mode** and **HDR / Samsung QLED** panels via a Sony PVM pipeline — cutting panel power draw with accurate color for academic and business work, zero eye strain.

---

## The NAI ecosystem

| Product | Role | Repo / Surface |
| --- | --- | --- |
| **NAI OS** | AI-first desktop shell (Win 11; Linux in dev), Weg dock, NAI Start, tiling | [cyberluke/NAI-OS](https://github.com/cyberluke/NAI-OS) |
| **Beehive OSS** | CPU/Vulkan/CUDA GGUF engine for **LUSI** & **NAI Navigator** (`Win & Linux`, `MIT`) | [cyberluke/beehive-oss](https://github.com/cyberluke/beehive-oss) |
| **LUSI** | EIP AI gateway: 6 modalities, local/hybrid/cloud (**SAP AI, Foundry, AWS, GCP, Azure**) (`Win & Linux`) | Companion gateway |
| **N-Pilot** | Dock assistant: chat, voice, explicit Vision, OS actions | [npilot-flyout](src/ui/svelte/npilot-flyout/) |
| **NAI Lattice** | Bloomberg-density terminal, **OpenFin FDC3**, CQRS lake (`Win & Linux`, `MIT/Apache-2.0`) | [cyberluke/NAI-Lattice](https://github.com/cyberluke/NAI-Lattice) |
| **NAI Files** | WinUI 3 explorer: **Pulse**, **NAI Media Lab** (46 FFmpeg 9 tools), Lattice search (WiX) | [cyberluke/NAI-Files](https://github.com/cyberluke/NAI-Files) |
| **NAI Office** | Office suite (C++ engine ancestry: LibreOffice) | [cyberluke/NAI-OFFICE](https://github.com/cyberluke/NAI-OFFICE) |
| **NAI Navigator** | Browser/PWA (ancestry: BrowserOS Classic (DISCONTINUED)), powered by **Beehive OSS** | Companion browser |
| **NAI Cards** | WebGPU PWA card studio with RTX ray-tracing | Companion PWA |
| **NAI PaintBrush** | Painting & video composition (VLC 4 + FFmpeg) | Companion app |

---

## Getting started

### Install on Windows 11

Download **NAI Setup Center** from [GitHub Releases](https://github.com/cyberluke/NAI-OS/releases) — a single-window installer that sets up NAI OS alongside trust certificates, prerequisites, **NAI Files** (signed WiX `.msi`), **NAI Lattice**, **LUSI Host**, and **Beehive OSS** (online or offline from an adjacent `NAI-Setup` folder with SHA-256 verification).

> **Note on code signing:** NAI OS uses an independent sovereign CA trust chain rather than a commercial public CA (see [`SECURITY.md`](SECURITY.md)). Early downloads may show a SmartScreen prompt until broader adoption builds reputation.

### Linux & Ubuntu (active development)

**Beehive OSS**, **LUSI**, and **NAI Lattice** are already working and tested on Linux. Full **Linux and Ubuntu** support for the **NAI OS** desktop environment is in active development.

---

## Architecture & building from source

| Layer | Technology / Location |
| --- | --- |
| Native OS host | Rust, Tauri 2, `windows-rs` on Windows 11 (`src/background/`); Linux/Ubuntu host in active development |
| Desktop UI & widgets | Svelte 5, TypeScript, CSS Modules — `src/ui/` |
| Shared command/event contracts | `libs/core/` (Rust macros generating TypeScript bindings) |
| NAI modules & catalogs | `src/background/modules/nai/` (`catalog.json`, `agentic_apps.json`) |
| Architecture & docs | [`documentation/npilot-extension-guide.md`](documentation/npilot-extension-guide.md), [`documentation/resource-guidelines.md`](documentation/resource-guidelines.md), [`docs/nai-coordination.md`](docs/nai-coordination.md) |

Windows 11 (x64), MSVC C++ build tools, Windows SDK, Rust, Node.js, Deno, and PowerShell 7:

```powershell
git clone https://github.com/cyberluke/NAI-OS.git
cd NAI-OS
git checkout nai
npm ci
npm run type-check
cargo check -p NAI-OS
npm run build:ui -- --production
npm run dev
```

### Modular component builds & hot-updates

UI modules, Store catalogs, Fancy Toolbar, Dock, N-Pilot, Settings, and themes can also be built and hot-updated individually as `.nai-pkg` archives without rebuilding the full MSIX:

```powershell
npm run build:packages              # build all 8 split packages + packages-index.json
npm run build:pkg:apps-launcher     # build a single component package
npm run build:pkg:store-catalog     # AI Apps + Agentic Apps catalogs & artwork
npm run build:pkg:fancy-toolbar     # Fancy Toolbar shell & plugins
npm run deploy:pkg:fancy-toolbar    # build + hot-deploy into a running NAI OS
nai-os-cli package list             # inspect active/available component versions
```

---

## Open source, heritage & contributing

NAI OS and its companion apps are independent codebases shaped through extensive rewrites, openly honoring their historical ancestors and underlying engines:

- **[Seelen UI](https://github.com/eythaann/Seelen-UI)** — early historical ancestor of **NAI OS**
- **[Files](https://github.com/files-community/Files)** — early historical ancestor of **NAI Files**
- **[LibreOffice](https://www.libreoffice.org/)** — early historical ancestor of **NAI Office**
- **[BrowserOS Classic (DISCONTINUED)](https://github.com/browseros-ai)** — early historical ancestor of **NAI Navigator**
- **[llama.cpp](https://github.com/ggml-org/llama.cpp)** & **[BeeLlama.cpp](https://github.com/Anbeeld/beellama.cpp)** — inference heritage powering **[Beehive OSS](https://github.com/cyberluke/beehive-oss)**
- **[VLC](https://www.videolan.org/vlc/)** — media engine heritage powering **NAI PaintBrush**

Contributions are welcome under [`CONTRIBUTING`](CONTRIBUTING) and [`CLA.md`](CLA.md). Report security issues privately via [`SECURITY.md`](SECURITY.md).

---

<a id="enterprise"></a>

## Beyond Open Source — Enterprise & Custom Solutions

NAI OS and the broader NAI stack are designed to be extended, customized, and integrated into your own ecosystem — without requiring your team to compile or maintain the entire platform alone.

Whether you are an independent developer, a financial institution, an AI startup, or an enterprise engineering team, we offer dedicated support and custom engineering.

We can help with:

- **Custom development** — tailored modules, dashboards, workspaces, and specialized workflows.
- **Enterprise integration** — existing infrastructure, internal APIs, proprietary systems, and FDC3 interoperability.
- **AI & AIOps** — agent orchestration, runtime observability, execution tracing, and intelligent automation.
- **Financial intelligence** — market data integrations, research terminals, and alternative data sources.
- **Private deployments** — self-hosted, on-premises, air-gapped, and hybrid environments (including sovereign certificate provisioning and offline media).
- **Hardware integration** — specialized compute infrastructure, accelerated local inference, and native system integrations.
- **Engineering partnerships** — architecture, consulting, long-term development, and commercial technical support.

Open source is our foundation, not the limit of what we can build together.

Have an unconventional idea, a complex integration, or a requirement that doesn't fit into a standard product?

**Let's talk. We like difficult engineering problems.**

📩 [satin@nanotrik.cz](mailto:satin@nanotrik.cz)

---

## Support independent open-source development

NAI OS is built independently in Europe and released free and open source under **AGPL-3.0-or-later** — no paywall, no venture-backed telemetry trap, and no mandatory cloud subscription. Voluntary donations directly fund ongoing open-source work and are separate from commercial services:

<div align="center">

**[Donate via Revolut](https://revolut.me/lukalita)**

<a href="https://revolut.me/lukalita">
  <img src="assets/revolut-qr.png" width="150" alt="Scan to donate via Revolut">
</a>

</div>

---

## License

Licensed under the **GNU Affero General Public License v3.0 or later (`AGPL-3.0-or-later`)**. See [`LICENSE`](LICENSE) for the full text.
