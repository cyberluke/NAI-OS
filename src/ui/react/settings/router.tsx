import { Route, Routes } from "react-router";

import { AppsConfiguration } from "./modules/appsConfigurations/infra/infra.tsx";
import { SettingsByMonitor } from "./modules/ByMonitor/infra/index.tsx";
import { DeveloperTools } from "./modules/developer/infra.tsx";
import { Information } from "./modules/extras/infrastructure.tsx";
import { General } from "./modules/general/infra/index.tsx";
import { Connections } from "./modules/connections/View.tsx";
import { ResourcesView } from "./modules/resources/infra.tsx";
import { Shortcuts } from "./modules/shortcuts/infrastructure.tsx";

import { Layout } from "./components/layout/index.tsx";
import { RoutePath } from "./components/navigation/routes.tsx";
import { NaiAgent, NaiLauncher, NaiPlatform, NaiStore } from "./modules/NAI/View.tsx";
import { Provisioning } from "./modules/Provisioning/View.tsx";
import { ThemeView } from "./modules/resources/Theme/View.tsx";
import { SingleWallpaperView } from "./modules/resources/Wallpapers/View.tsx";
import { WidgetView } from "./modules/resources/Widget/View.tsx";

export function Routing() {
  return (
    <Routes>
      <Route Component={Layout}>
        <Route index Component={NaiLauncher} />
        <Route path={RoutePath.Store} Component={NaiStore} />
        <Route path={RoutePath.Agent} Component={NaiAgent} />
        <Route path={RoutePath.Platform} Component={NaiPlatform} />
        <Route path={RoutePath.Provisioning} Component={Provisioning} />
        <Route path={RoutePath.General} Component={General} />
        <Route path={RoutePath.Connections} Component={Connections} />
        <Route path={RoutePath.Resource + "/*"} Component={ResourcesView} />
        <Route path={RoutePath.SettingsByMonitor} Component={SettingsByMonitor} />
        <Route path={RoutePath.Shortcuts} Component={Shortcuts} />
        <Route path={RoutePath.SettingsByApplication} Component={AppsConfiguration} />
        <Route path={RoutePath.Extras} Component={Information} />
        <Route path={RoutePath.DevTools} Component={DeveloperTools} />
        <Route path="widget" Component={WidgetView} />
        <Route path="theme" Component={ThemeView} />
        <Route path="wallpaper" Component={SingleWallpaperView} />
      </Route>
    </Routes>
  );
}
