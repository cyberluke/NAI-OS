import { useDarkMode } from "libs/ui/react/utils/styling.ts";
import { ConfigProvider, theme } from "antd";
import { Component, type ErrorInfo, type ReactNode, useEffect } from "react";
import { Color, Widget } from "@seelen-ui/lib";

import { Routing } from "./router.tsx";
import { ThumbnailGeneratorModal } from "./components/ThumbnailGeneratorModal/index.tsx";
import { settings } from "./state/mod.ts";
import { uiColors } from "./state/system.ts";

/** A render error in ANY subtree used to abort the whole React commit on first
 *  mount, which stalled Settings permanently on the splashscreen. Catch it at
 *  the top: surface the real error to the NAI log (so it is diagnosable) and
 *  render a minimal fallback instead of freezing the window. */
class SettingsErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  constructor(props: { children: ReactNode }) {
    super(props);
    this.state = { error: null };
  }

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error(
      `[settings] render error: ${error?.stack || String(error)} | componentStack: ${info?.componentStack || "none"}`,
    );
  }

  render() {
    if (this.state.error) {
      return (
        <div
          style={{
            padding: 24,
            fontFamily: "sans-serif",
            color: "var(--color-gray-900, #333)",
            background: "var(--color-gray-50, #fff)",
            height: "100%",
          }}
        >
          <h3>Something went wrong rendering settings</h3>
          <p style={{ whiteSpace: "pre-wrap" }}>{String(this.state.error)}</p>
        </div>
      );
    }
    return this.props.children;
  }
}

export function App() {
  const isDarkMode = useDarkMode();

  const activeThemes = settings.value.activeThemes ?? [];
  const isSolarisTheme = activeThemes.some((id) => String(id) === "@nai/solaris-workstation");

  useEffect(() => {
    try {
      localStorage.setItem("nai:solaris-theme-active", isSolarisTheme ? "1" : "0");
    } catch {
      // non-fatal
    }
  }, [isSolarisTheme]);

  useEffect(() => {
    Widget.self.ready();
  }, []);

  // `uiColors` is initialized with an EMPTY default during boot (so other
  // modules never throw "LazySignal was not initialized"), but the real palette
  // arrives asynchronously. Building `new Color(uiColors.value.accent_light)`
  // on an empty `{}` reads an undefined accent and THROWS on the very first
  // render — aborting the mount before the splashscreen-hide effect runs and
  // freezing the window on the NAIO splash. Fall back to a neutral color object
  // until the palette is populated; system.ts applies the real variables later.
  const hasPalette = !!uiColors.value && Object.keys(uiColors.value as object).length > 0;
  const accentKey = isDarkMode ? "accent_light" : "accent_dark";
  // Build a color from the accent ONLY when it is a well-formed `{r,g,b,a}`
  // object. `Color.toHexString()` reads `this.a` and calls `this.a.toString(16)`
  // when `a !== 255`, so any missing field (including `a`) THROWS
  // "Cannot read properties of undefined (reading 'toString')" right in App's
  // render — which aborts the commit, so the splash-hide effect never runs and
  // the window freezes on the logo. Always fall back to a fully-formed color.
  const accentObj = hasPalette ? (uiColors.value as any)?.[accentKey] : null;
  const validAccent = accentObj &&
      typeof accentObj === "object" &&
      typeof accentObj.r === "number" &&
      typeof accentObj.g === "number" &&
      typeof accentObj.b === "number" &&
      typeof accentObj.a === "number"
    ? accentObj
    : null;
  const color = new Color(validAccent ?? { r: 22, g: 119, b: 255, a: 255 });

  return (
    <SettingsErrorBoundary>
      <ConfigProvider
        componentSize="small"
        theme={{
          token: {
            colorPrimary: color.toHexString(),
            borderRadius: 0,
            borderRadiusLG: 0,
            borderRadiusSM: 0,
            borderRadiusXS: 0,
          },
          algorithm: isDarkMode ? theme.darkAlgorithm : theme.defaultAlgorithm,
        }}
      >
        <Routing />
        <ThumbnailGeneratorModal />
        </ConfigProvider>
    </SettingsErrorBoundary>
  );
}
