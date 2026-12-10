export const WEB_SCROLLBAR_WIDTH = "thin";
export const WEB_SCROLLBAR_SIZE_PX = 8;
export const WEB_SCROLLBAR_RESTING_OPACITY = 0.4;
// The overlay scrollbar's thumb and its gap from the scroll container's right edge.
export const OVERLAY_SCROLLBAR_THUMB_PX = 6;
export const OVERLAY_SCROLLBAR_EDGE_INSET_PX = 4;

export function webScrollbarThumbColor(
  handleColor: string,
  opacity = WEB_SCROLLBAR_RESTING_OPACITY,
): string {
  return `color-mix(in srgb, ${handleColor} ${opacity * 100}%, transparent)`;
}

export function webScrollbarColor(handleColor: string): string {
  return `${webScrollbarThumbColor(handleColor)} transparent`;
}
