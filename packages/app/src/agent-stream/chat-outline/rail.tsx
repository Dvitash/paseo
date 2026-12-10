import type { ActivePromptSource, ChatOutlineMark } from "./model";

export interface ChatOutlineRailProps {
  marks: ChatOutlineMark[];
  promptCount: number;
  activePrompt: ActivePromptSource;
  onJumpToPrompt: (seq: number) => void;
  onJumpToMessage: (messageId: string) => void;
}

// The outline is a wide-layout pointer affordance. Native navigates the transcript by
// scrolling, so there is no rail to render.
export function ChatOutlineRail(_props: ChatOutlineRailProps): null {
  return null;
}
