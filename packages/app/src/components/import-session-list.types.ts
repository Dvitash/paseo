import type { ReactElement, ReactNode } from "react";

export interface ImportSessionListProps<Item> {
  data: ReadonlyArray<Item>;
  keyExtractor: (item: Item) => string;
  renderItem: (item: Item) => ReactNode;
  header: ReactElement | null;
  footer: ReactElement | null;
  /** Index of the keyboard's row; the list scrolls it into view. -1 when none. */
  activeIndex: number;
}

export type ImportSessionListComponent = <Item>(
  props: ImportSessionListProps<Item>,
) => ReactElement;
