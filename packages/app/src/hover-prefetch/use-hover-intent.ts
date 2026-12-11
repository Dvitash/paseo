import { useCallback, useEffect, useMemo, useRef } from "react";
import { HOVER_INTENT_DELAY_MS } from "@/hover-prefetch";

/** Runs `onIntent` once the pointer has rested on an element; `cancel` on pointer leave. */
export function useHoverIntent(onIntent: () => void): { start: () => void; cancel: () => void } {
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancel = useCallback(() => {
    if (timerRef.current === null) return;
    clearTimeout(timerRef.current);
    timerRef.current = null;
  }, []);
  const start = useCallback(() => {
    cancel();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      onIntent();
    }, HOVER_INTENT_DELAY_MS);
  }, [cancel, onIntent]);
  useEffect(() => cancel, [cancel]);
  return useMemo(() => ({ start, cancel }), [start, cancel]);
}
