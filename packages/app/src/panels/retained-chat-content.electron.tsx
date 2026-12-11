import type { ReactNode } from "react";
import { RetainedChatContent as WebChat } from "./retained-chat-content.web";

// A quick switch back can reuse the chat's layout effects without a Suspense reveal.
export function RetainedChatContent({ children }: { children: ReactNode }) {
  return <WebChat freezeDelayMs={750}>{children}</WebChat>;
}
