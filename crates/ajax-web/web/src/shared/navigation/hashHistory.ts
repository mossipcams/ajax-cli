export const BACK_FALLBACK_MS = 400;

let fallbackTimer: ReturnType<typeof setTimeout> | undefined;
let hashchangeHandler: (() => void) | undefined;

function cancelGuard(): void {
  if (fallbackTimer !== undefined) {
    clearTimeout(fallbackTimer);
    fallbackTimer = undefined;
  }
  if (hashchangeHandler !== undefined) {
    window.removeEventListener("hashchange", hashchangeHandler);
    hashchangeHandler = undefined;
  }
}

function replaceCurrentEntry(hash: string): void {
  location.replace(`${location.pathname}${location.search}${hash}`);
}

function currentState(): Record<string, unknown> {
  const state = history.state as Record<string, unknown> | null;
  if (state !== null && typeof state === "object") {
    return state;
  }
  return {};
}

export function navigateHash(hash: string): void {
  if (hash === location.hash) {
    return;
  }
  const previousHash = location.hash;
  location.hash = hash;
  history.replaceState(
    { ...currentState(), ajaxPrevHash: previousHash },
    "",
  );
}

export function navigateBack(hash: string): void {
  cancelGuard();
  if (currentState().ajaxPrevHash !== hash) {
    replaceCurrentEntry(hash);
    return;
  }
  const hashBefore = location.hash;
  history.back();
  const handler = (): void => {
    cancelGuard();
  };
  hashchangeHandler = handler;
  window.addEventListener("hashchange", handler);
  fallbackTimer = setTimeout(() => {
    const pendingHandler = hashchangeHandler;
    fallbackTimer = undefined;
    hashchangeHandler = undefined;
    if (pendingHandler !== undefined) {
      window.removeEventListener("hashchange", pendingHandler);
    }
    if (location.hash === hashBefore) {
      replaceCurrentEntry(hash);
    }
  }, BACK_FALLBACK_MS);
}
