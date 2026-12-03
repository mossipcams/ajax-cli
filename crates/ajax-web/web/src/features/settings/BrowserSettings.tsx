import { useEffect, useRef, useState } from "react";
import {
  fetchBrowserSettings,
  resetBrowserProfile,
  restartBrowser,
  updateBrowserSettings,
  type BrowserMode,
  type BrowserSettings as BrowserSettingsPayload,
  type BrowserViewport,
} from "@/shared/lib/api";
import { Button } from "@/shared/ui/button";

type ArmedChange =
  | { kind: "mode"; value: BrowserMode }
  | { kind: "viewport"; value: BrowserViewport };

export default function BrowserSettings() {
  const [settings, setSettings] = useState<BrowserSettingsPayload | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [armed, setArmed] = useState<ArmedChange | null>(null);
  const [resetArmed, setResetArmed] = useState(false);
  const [pending, setPending] = useState(false);
  const [statusError, setStatusError] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    void fetchBrowserSettings()
      .then((next) => {
        if (!mounted.current) return;
        setSettings(next);
        setUnavailable(false);
      })
      .catch(() => {
        if (!mounted.current) return;
        setUnavailable(true);
        setSettings(null);
      });
    return () => {
      mounted.current = false;
    };
  }, []);

  function disabled(): boolean {
    return unavailable || pending;
  }

  function selectMode(value: BrowserMode) {
    if (disabled() || !settings || settings.mode === value) return;
    setStatusError(null);
    setArmed({ kind: "mode", value });
    setResetArmed(false);
  }

  function selectViewport(value: BrowserViewport) {
    if (disabled() || !settings || settings.viewport === value) return;
    setStatusError(null);
    setArmed({ kind: "viewport", value });
    setResetArmed(false);
  }

  function cancelArmed() {
    setArmed(null);
  }

  async function confirmArmed() {
    if (!armed) return;
    setPending(true);
    setStatusError(null);
    try {
      const patch =
        armed.kind === "mode" ? { mode: armed.value } : { viewport: armed.value };
      const next = await updateBrowserSettings(patch);
      if (!mounted.current) return;
      setSettings(next);
      setArmed(null);
    } catch (error) {
      if (!mounted.current) return;
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      if (mounted.current) setPending(false);
    }
  }

  async function doRestart() {
    if (disabled()) return;
    setPending(true);
    setStatusError(null);
    setArmed(null);
    setResetArmed(false);
    try {
      await restartBrowser();
    } catch (error) {
      if (!mounted.current) return;
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      if (mounted.current) setPending(false);
    }
  }

  function requestReset() {
    if (disabled()) return;
    setStatusError(null);
    setArmed(null);
    setResetArmed(true);
  }

  async function confirmReset() {
    setPending(true);
    setStatusError(null);
    try {
      await resetBrowserProfile();
      if (!mounted.current) return;
      setResetArmed(false);
    } catch (error) {
      if (!mounted.current) return;
      setStatusError(error instanceof Error ? error.message : String(error));
    } finally {
      if (mounted.current) setPending(false);
    }
  }

  function cancelReset() {
    setResetArmed(false);
  }

  return (
    <div className="settings-section" data-testid="browser-settings">
      <h3>Browser</h3>
      {unavailable ? <p className="settings-note">Browser unavailable</p> : null}

      <p className="settings-note browser-settings-label">Mode</p>
      <div className="browser-settings-choices" role="group" aria-label="Browser mode">
        <Button
          type="button"
          variant="secondary"
          disabled={disabled()}
          aria-pressed={settings?.mode === "headless"}
          data-testid="browser-settings-mode-headless"
          onClick={() => selectMode("headless")}
        >
          Headless
        </Button>
        <Button
          type="button"
          variant="secondary"
          disabled={disabled()}
          aria-pressed={settings?.mode === "headed"}
          data-testid="browser-settings-mode-headed"
          onClick={() => selectMode("headed")}
        >
          Headed
        </Button>
      </div>

      <p className="settings-note browser-settings-label">Viewport</p>
      <div className="browser-settings-choices" role="group" aria-label="Browser viewport">
        <Button
          type="button"
          variant="secondary"
          disabled={disabled()}
          aria-pressed={settings?.viewport === "mobile"}
          data-testid="browser-settings-viewport-mobile"
          onClick={() => selectViewport("mobile")}
        >
          Mobile
        </Button>
        <Button
          type="button"
          variant="secondary"
          disabled={disabled()}
          aria-pressed={settings?.viewport === "desktop"}
          data-testid="browser-settings-viewport-desktop"
          onClick={() => selectViewport("desktop")}
        >
          Desktop
        </Button>
      </div>

      {armed ? (
        <div className="browser-settings-confirm" data-testid="browser-settings-reload-confirm">
          <p className="settings-note">This will reload open tabs</p>
          <div className="browser-settings-confirm-actions">
            <Button
              type="button"
              variant="default"
              disabled={pending}
              data-testid="browser-settings-confirm"
              onClick={() => void confirmArmed()}
            >
              Confirm
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={pending}
              data-testid="browser-settings-cancel"
              onClick={cancelArmed}
            >
              Cancel
            </Button>
          </div>
        </div>
      ) : null}

      <Button
        type="button"
        variant="secondary"
        disabled={disabled()}
        data-testid="browser-settings-restart"
        onClick={() => void doRestart()}
      >
        Restart browser
      </Button>

      {resetArmed ? (
        <div className="browser-settings-confirm" data-testid="browser-settings-reset-armed">
          <p className="settings-note">Signs you out of every site</p>
          <div className="browser-settings-confirm-actions">
            <Button
              type="button"
              variant="destructive"
              disabled={pending}
              data-testid="browser-settings-reset-confirm"
              onClick={() => void confirmReset()}
            >
              Confirm
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={pending}
              data-testid="browser-settings-reset-cancel"
              onClick={cancelReset}
            >
              Cancel
            </Button>
          </div>
        </div>
      ) : (
        <Button
          type="button"
          variant="secondary"
          disabled={disabled()}
          data-testid="browser-settings-reset"
          onClick={requestReset}
        >
          Reset profile
        </Button>
      )}

      <a
        className="pill browser-settings-open"
        href="#/browser"
        data-testid="browser-settings-open"
      >
        Open browser
      </a>

      {statusError ? (
        <p className="settings-status" role="status" data-testid="browser-settings-status">
          {statusError}
        </p>
      ) : null}
    </div>
  );
}