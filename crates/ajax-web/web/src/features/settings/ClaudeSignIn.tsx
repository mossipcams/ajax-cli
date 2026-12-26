import { useEffect, useRef, useState } from "react";
import * as api from "@/shared/lib/api";
import type { ClaudeLoginState, ClaudeLoginTarget } from "@/shared/lib/api";
import { Button } from "@/shared/ui/button";

const CLAUDE_LOGIN_POLL_MS = 2000;

interface Props {
  onSignedIn?: () => void;
}

function isActive(phase: ClaudeLoginState["phase"]): boolean {
  return phase === "starting" || phase === "waiting" || phase === "verifying";
}

function isTrustedUrl(url: string): boolean {
  return url.startsWith("https://claude.ai/") || url.startsWith("https://claude.com/");
}

export default function ClaudeSignIn({ onSignedIn }: Props) {
  const [state, setState] = useState<ClaudeLoginState | null>(null);
  const [code, setCode] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [starting, setStarting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const generationRef = useRef(0);
  const notifiedRef = useRef(false);
  const onSignedInRef = useRef(onSignedIn);
  onSignedInRef.current = onSignedIn;

  function applyState(next: ClaudeLoginState, initial = false) {
    if (!mountedRef.current) return;
    if (next.phase !== "waiting") setSubmitError(null);
    setState(next);
    if (next.phase === "succeeded" && !initial && !notifiedRef.current) {
      notifiedRef.current = true;
      onSignedInRef.current?.();
    }
  }

  useEffect(() => {
    mountedRef.current = true;
    let cancelled = false;
    api
      .fetchClaudeLogin()
      .then((value) => {
        if (!mountedRef.current || cancelled) return;
        applyState(value, true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      mountedRef.current = false;
    };
  }, []);

  const active = state !== null && isActive(state.phase);

  useEffect(() => {
    if (!active) return;
    const timer = setInterval(async () => {
      if (!mountedRef.current) return;
      const generation = generationRef.current;
      let next: ClaudeLoginState;
      try {
        next = await api.fetchClaudeLogin();
      } catch {
        return;
      }
      if (!mountedRef.current || generation !== generationRef.current) return;
      applyState(next);
    }, CLAUDE_LOGIN_POLL_MS);
    return () => clearInterval(timer);
  }, [active]);

  async function startSignIn(target: ClaudeLoginTarget) {
    const generation = ++generationRef.current;
    notifiedRef.current = false;
    setStarting(true);
    setSubmitError(null);
    setCode("");
    try {
      const started = await api.startClaudeLogin(target);
      if (!mountedRef.current || generation !== generationRef.current) return;
      applyState(started);
    } catch (error) {
      if (!mountedRef.current || generation !== generationRef.current) return;
      setState((current) =>
        current
          ? { ...current, phase: "failed" as const, target, message: error instanceof Error ? error.message : "could not start sign-in" }
          : current,
      );
    } finally {
      if (mountedRef.current) setStarting(false);
    }
  }

  async function cancelSignIn() {
    const generation = ++generationRef.current;
    try {
      const cancelled = await api.cancelClaudeLogin();
      if (!mountedRef.current || generation !== generationRef.current) return;
      applyState(cancelled);
    } catch (error) {
      void error;
    }
  }

  async function submitCode(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = code.trim();
    if (!trimmed || submitting) return;
    const generation = ++generationRef.current;
    setCode("");
    setSubmitting(true);
    setSubmitError(null);
    try {
      const next = await api.submitClaudeLoginCode(trimmed);
      if (!mountedRef.current || generation !== generationRef.current) return;
      applyState(next);
    } catch (error) {
      if (!mountedRef.current || generation !== generationRef.current) return;
      setSubmitError(error instanceof Error ? error.message : "could not finish sign-in");
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  }

  if (!state) return null;

  const disabled = active || starting || submitting;
  const trimmedCode = code.trim();

  return (
    <>
      {state.targets.map((target) => (
        <Button
          key={target}
          type="button"
          data-testid={`claude-sign-in-${target}`}
          disabled={disabled}
          onClick={() => void startSignIn(target)}
        >
          {state.targets.length > 1 ? `Sign in to Claude (${target})` : "Sign in to Claude"}
        </Button>
      ))}
      {state.targets.length > 1 ? (
        <p className="settings-note">Tasks in the sandbox use the sandbox login. Tasks with the sandbox off use the host login.</p>
      ) : null}
      {state.phase === "starting" ? (
        <>
          <p className="settings-status">Starting Claude sign-in…</p>
          <Button type="button" variant="secondary" data-testid="claude-sign-in-cancel" onClick={() => void cancelSignIn()}>
            Cancel
          </Button>
        </>
      ) : null}
      {state.phase === "verifying" ? (
        <>
          <p className="settings-status">Checking the code…</p>
          <Button type="button" variant="secondary" data-testid="claude-sign-in-cancel" onClick={() => void cancelSignIn()}>
            Cancel
          </Button>
        </>
      ) : null}
      {state.phase === "waiting" ? (
        isTrustedUrl(state.url) ? (
          <>
            <Button asChild>
              <a
                data-testid="claude-sign-in-link"
                href={state.url}
                target="_blank"
                rel="noopener noreferrer"
                style={{ display: "inline-flex", textDecoration: "none", marginBottom: 10 }}
              >
                Open Claude sign-in
              </a>
            </Button>
            <p className="settings-note">Approve the sign-in, copy the code Claude shows, then paste it here.</p>
            <form onSubmit={submitCode} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <label htmlFor="claude-sign-in-code-input">Sign-in code</label>
              <input
                id="claude-sign-in-code-input"
                data-testid="claude-sign-in-code"
                type="text"
                autoComplete="off"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                enterKeyHint="done"
                value={code}
                onChange={(event) => setCode(event.target.value)}
                style={{ width: "100%", fontSize: 16, minHeight: 44 }}
              />
              <div style={{ display: "flex", gap: 10 }}>
                <Button type="submit" disabled={!trimmedCode || submitting}>
                  Finish sign-in
                </Button>
                <Button type="button" variant="secondary" data-testid="claude-sign-in-cancel" onClick={() => void cancelSignIn()}>
                  Cancel
                </Button>
              </div>
            </form>
            {submitError ? (
              <p className="settings-status" data-testid="claude-sign-in-error">
                Sign-in failed: {submitError}
              </p>
            ) : null}
          </>
        ) : (
          <>
            <p className="settings-status" data-testid="claude-sign-in-error">
              Sign-in failed: unexpected sign-in link
            </p>
            <Button type="button" variant="secondary" data-testid="claude-sign-in-cancel" onClick={() => void cancelSignIn()}>
              Cancel
            </Button>
          </>
        )
      ) : null}
      {state.phase === "succeeded" ? (
        <p className="settings-status">
          {state.targets.length > 1 ? `Signed in to Claude (${state.target}).` : "Signed in to Claude."}
        </p>
      ) : null}
      {state.phase === "failed" ? (
        <p className="settings-status" data-testid="claude-sign-in-error">
          Sign-in failed: {state.message}
        </p>
      ) : null}
    </>
  );
}
