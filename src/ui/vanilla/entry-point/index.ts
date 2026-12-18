import "../../../../libs/core/styles/colors.css";
import "../../../../libs/core/styles/spacings.css";
import "../../../../libs/core/styles/shadows.css";

import { _invoke } from "./_tauri";
import "./ConsoleWrapper.ts";
import "./LivenessProve.ts";
import "./MainSetup.ts";
import "./PreventDefaults.ts";
import "./UxImprovements.ts";
import { tooltipController } from "../../../../libs/ui/tooltip/index.ts";

// Canonical system-wide tooltips: one presenter instance, cursor-follow
// behavior, bubble/sparkle animations — identical in every webview.
tooltipController.attach();

_invoke("record_boot_stage", { stage: "bootstrap.module.loaded" }).catch(() => {});
