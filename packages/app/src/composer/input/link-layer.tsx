import type { ComposerLink } from "./links";

export interface ComposerLinkLayerProps {
  /** The draft's links; the layer shows nothing without any. */
  links: readonly ComposerLink[];
  text: string;
  textArea: HTMLElement | null;
}

/** Native text inputs keep their own link handling; the drawn layer is web only. */
export function ComposerLinkLayer(_props: ComposerLinkLayerProps): null {
  return null;
}
