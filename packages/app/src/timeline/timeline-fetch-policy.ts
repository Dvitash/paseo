// Count is projected timeline items, not delta chunks. Fetch responses never return
// tool lifecycle deltas; `sourceSeqRanges` maps projected items back to source seqs.
export const TIMELINE_FETCH_PAGE_SIZE = 40;

// Get the newest turns on screen first. The viewport requests older pages if needed.
export const TIMELINE_INITIAL_PAGE_SIZE = 16;
