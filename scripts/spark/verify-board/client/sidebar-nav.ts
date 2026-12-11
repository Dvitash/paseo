import { useSyncExternalStore } from "react";
import { runtime } from "./ui";

// Bridges the mounted BoardScreen, BoardSidebarView, and global Alt+ArrowUp/Down actions.
type Listener = () => void;
type TabListener = (tab: string) => void;
type Stepper = (delta: -1 | 1) => void;

let activeBoardTab: string | null = null;
const tabListeners = new Set<Listener>();
const tabRequests = new Set<TabListener>();
let sidebarStepper: Stepper | null = null;

export function setActiveBoardTab(tab: string | null) {
  if (activeBoardTab === tab) return;
  activeBoardTab = tab;
  for (const fn of tabListeners) fn();
}

export function getActiveBoardTab(): string | null {
  return activeBoardTab;
}

export function useActiveBoardTab(): string | null {
  return useSyncExternalStore(
    (cb) => {
      tabListeners.add(cb);
      return () => tabListeners.delete(cb);
    },
    getActiveBoardTab,
    getActiveBoardTab,
  );
}

export function subscribeBoardTabRequest(fn: TabListener): () => void {
  tabRequests.add(fn);
  return () => tabRequests.delete(fn);
}

export function openBoardTab(tab: string) {
  // Opening a new route remounts the board and discards its live data and chat.
  if (tabRequests.size > 0) {
    for (const fn of tabRequests) fn(tab);
    return;
  }
  runtime.client?.openScreen({ screenId: "board", params: { tab } });
}

export function registerSidebarStepper(stepper: Stepper | null): () => void {
  sidebarStepper = stepper;
  return () => {
    if (sidebarStepper === stepper) sidebarStepper = null;
  };
}

export function stepSidebar(delta: -1 | 1) {
  sidebarStepper?.(delta);
}
