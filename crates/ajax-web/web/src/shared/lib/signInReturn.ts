const SIGN_IN_RETURN_KEY = "ajax.pwa.sign-in-return";
const SIGN_IN_RETURN_MAX_AGE_MS = 10 * 60 * 1000;

export function rememberSignInReturn(hash: string = window.location.hash): void {
  try {
    if (!hash || hash === "#/") {
      localStorage.removeItem(SIGN_IN_RETURN_KEY);
    } else {
      localStorage.setItem(SIGN_IN_RETURN_KEY, JSON.stringify({ hash, at: Date.now() }));
    }
  } catch (error) {
    void error;
  }
}

export function restoreSignInReturn(): void {
  let raw: string | null;
  try {
    raw = localStorage.getItem(SIGN_IN_RETURN_KEY);
  } catch {
    raw = null;
  }
  try {
    if (raw && (!window.location.hash || window.location.hash === "#/")) {
      let parsed: unknown;
      try {
        parsed = JSON.parse(raw);
      } catch {
        parsed = null;
      }
      if (
        typeof parsed === "object" &&
        parsed !== null &&
        typeof (parsed as { hash?: unknown }).hash === "string" &&
        (parsed as { hash: string }).hash.startsWith("#/") &&
        typeof (parsed as { at?: unknown }).at === "number"
      ) {
        const age = Date.now() - (parsed as { at: number }).at;
        if (age >= 0 && age <= SIGN_IN_RETURN_MAX_AGE_MS) {
          window.history.replaceState(
            null,
            "",
            `${window.location.pathname}${window.location.search}${(parsed as { hash: string }).hash}`,
          );
        }
      }
    }
  } catch (error) {
    void error;
  } finally {
    try {
      localStorage.removeItem(SIGN_IN_RETURN_KEY);
    } catch (error) {
      void error;
    }
  }
}
