import type { RefObject } from "react";

function columnsIn(grid: HTMLElement) {
  const template = getComputedStyle(grid).gridTemplateColumns;
  return Math.max(1, template.split(" ").filter(Boolean).length);
}

export function resultDestination(
  key: string,
  current: number,
  count: number,
  grid: HTMLElement,
  modified: boolean
) {
  const columns = columnsIn(grid);
  const rowStart = Math.floor(current / columns) * columns;
  const rowEnd = Math.min(count - 1, rowStart + columns - 1);
  if (key === "ArrowLeft") {
    return current > rowStart ? current - 1 : current;
  }
  if (key === "ArrowRight") {
    return current < rowEnd ? current + 1 : current;
  }
  if (key === "ArrowUp") {
    return current - columns;
  }
  if (key === "ArrowDown") {
    return Math.min(count - 1, current + columns);
  }
  if (key === "Home") {
    return modified ? 0 : rowStart;
  }
  if (key === "End") {
    return modified ? count - 1 : rowEnd;
  }
  if (key === "PageUp" || key === "PageDown") {
    const card = grid.querySelector<HTMLElement>("[data-media-id]");
    const rowHeight = card?.getBoundingClientRect().height ?? 1;
    const rows = Math.max(1, Math.floor(window.innerHeight / rowHeight));
    const delta = rows * columns * (key === "PageUp" ? -1 : 1);
    return Math.max(0, Math.min(count - 1, current + delta));
  }
  return current;
}

export function focusResult(
  gridRef: RefObject<HTMLUListElement | null>,
  id: string
) {
  const card = gridRef.current?.querySelector<HTMLElement>(
    `[data-media-id="${CSS.escape(id)}"]`
  );
  card?.focus();
  card?.scrollIntoView({ block: "nearest", inline: "nearest" });
}
