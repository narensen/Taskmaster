import type { ReactNode, RefObject } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";

export interface VirtualRunListProps<T> {
  items: T[];
  scrollerRef: RefObject<HTMLDivElement | null>;
  estimateSize: (index: number) => number;
  getKey: (item: T) => string;
  renderItem: (item: T) => ReactNode;
}

export function VirtualRunList<T>({
  items,
  scrollerRef,
  estimateSize,
  getKey,
  renderItem,
}: VirtualRunListProps<T>) {
  const virtual = useVirtualizer({
    count: items.length,
    getScrollElement: () => scrollerRef.current,
    estimateSize,
    overscan: 10,
  });

  return (
    <div style={{ height: virtual.getTotalSize(), position: "relative" }}>
      {virtual.getVirtualItems().map((v) => {
        const item = items[v.index]!;
        return (
          <div
            key={getKey(item)}
            ref={virtual.measureElement}
            data-index={v.index}
            className="vrow"
            style={{ transform: `translateY(${v.start}px)` }}
          >
            {renderItem(item)}
          </div>
        );
      })}
    </div>
  );
}
