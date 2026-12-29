export interface ReadingAnchor {
  block: Element;
  top: number;
  rowId: string;
  rowTop: number;
}

export interface SavedPlace {
  rowId: string;
  offset: number;
}

const BLOCK_SELECTOR = "p,pre,h1,h2,h3,h4,h5,h6,li,table,button,span";

function findRow(thread: HTMLElement, rowId: string): Element | null {
  const rows = thread.querySelectorAll("[data-row-id]");
  for (const row of Array.from(rows)) {
    if (row.getAttribute("data-row-id") === rowId) {
      return row;
    }
  }
  return null;
}

function visibleChildren(el: Element, threadTop: number): Element[] {
  return Array.from(el.children).filter((child) => {
    const rect = child.getBoundingClientRect();
    return rect.bottom - rect.top > 0 && rect.bottom > threadTop + 1;
  });
}

function firstStartingBlock(el: Element, threadTop: number, threadBottom: number): Element | null {
  const children = visibleChildren(el, threadTop);
  if (el.matches(BLOCK_SELECTOR) || children.length === 0) {
    const top = el.getBoundingClientRect().top;
    return top >= threadTop - 1 && top < threadBottom ? el : null;
  }
  for (const child of children) {
    const found = firstStartingBlock(child, threadTop, threadBottom);
    if (found) {
      return found;
    }
  }
  return null;
}

export function pickAnchor(thread: HTMLElement): ReadingAnchor | null {
  const rows = Array.from(thread.querySelectorAll("[data-row-id]"));
  if (rows.length === 0) {
    return null;
  }
  const threadTop = thread.getBoundingClientRect().top;
  const threadBottom = thread.getBoundingClientRect().bottom;
  let low = 0;
  let high = rows.length - 1;
  let first = rows.length;
  while (low <= high) {
    const mid = Math.floor((low + high) / 2);
    if (rows[mid].getBoundingClientRect().bottom > threadTop + 1) {
      first = mid;
      high = mid - 1;
    } else {
      low = mid + 1;
    }
  }
  const startIndex = first < rows.length ? first : rows.length - 1;
  for (let index = startIndex; index < rows.length; index++) {
    const candidate = rows[index];
    if (candidate.getBoundingClientRect().top >= threadBottom) {
      break;
    }
    const found = firstStartingBlock(candidate, threadTop, threadBottom);
    if (found) {
      return {
        block: found,
        top: found.getBoundingClientRect().top,
        rowId: candidate.getAttribute("data-row-id") ?? "",
        rowTop: candidate.getBoundingClientRect().top,
      };
    }
  }
  let block: Element = rows[startIndex];
  while (!block.matches(BLOCK_SELECTOR)) {
    const children = visibleChildren(block, threadTop);
    if (children.length === 0) {
      break;
    }
    block = children[0];
  }
  return {
    block,
    top: block.getBoundingClientRect().top,
    rowId: rows[startIndex].getAttribute("data-row-id") ?? "",
    rowTop: rows[startIndex].getBoundingClientRect().top,
  };
}

export function anchorDrift(thread: HTMLElement, anchor: ReadingAnchor): number | null {
  if (thread.contains(anchor.block)) {
    return anchor.block.getBoundingClientRect().top - anchor.top;
  }
  const row = findRow(thread, anchor.rowId);
  if (!row) {
    return null;
  }
  return row.getBoundingClientRect().top - anchor.rowTop;
}

export function savePlace(thread: HTMLElement, anchor: ReadingAnchor): SavedPlace {
  return { rowId: anchor.rowId, offset: anchor.rowTop - thread.getBoundingClientRect().top };
}

export function placeDrift(thread: HTMLElement, place: SavedPlace): number | null {
  const row = findRow(thread, place.rowId);
  if (!row) {
    return null;
  }
  return row.getBoundingClientRect().top - thread.getBoundingClientRect().top - place.offset;
}
