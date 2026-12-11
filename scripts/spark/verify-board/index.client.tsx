/* oxlint-disable react-perf/jsx-no-new-function-as-prop */
import type { PluginClientContext, PluginSidebarItemProps } from "@getpaseo/plugin/client";
import { SidebarRow } from "@getpaseo/plugin/client/ui";
import { BoardScreen } from "./client/screen";
import { BoardSidebarView } from "./client/sidebar";
import { stepSidebar } from "./client/sidebar-nav";
import { runtime } from "./client/ui";

function BoardItem({ currentScreen, openScreen }: PluginSidebarItemProps) {
  return (
    <SidebarRow
      icon="ClipboardCheck"
      active={currentScreen?.screenId === "board"}
      onPress={() => openScreen({ screenId: "board" })}
    />
  );
}

export default function contribute(client: PluginClientContext) {
  runtime.client = client;
  client.addScreen({ id: "board", title: "Projects", Component: BoardScreen });
  client.addSidebarHeaderItem({ id: "board", title: "Projects", Component: BoardItem });
  client.addSidebarView({
    id: "projects-adhoc",
    title: "Projects & Terminals",
    description: "Working board projects on top, agents and terminals below.",
    Component: BoardSidebarView,
  });
  client.addAction({
    id: "sidebar.prev",
    title: "Previous sidebar item",
    context: "global",
    run: () => stepSidebar(-1),
  });
  client.addAction({
    id: "sidebar.next",
    title: "Next sidebar item",
    context: "global",
    run: () => stepSidebar(1),
  });
  client.addKeybinding({ action: "sidebar.prev", combo: "Alt+ArrowUp" });
  client.addKeybinding({ action: "sidebar.next", combo: "Alt+ArrowDown" });
  return () => {
    runtime.client = null;
  };
}
