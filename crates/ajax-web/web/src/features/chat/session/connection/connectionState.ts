export type SessionConnectionState =
  | "connecting"
  | "connected"
  | "starting"
  | "waiting"
  | "failed"
  | "disposed";

export function initialConnectionState(): SessionConnectionState {
  return "connecting";
}

export function connectionStateIsActive(state: SessionConnectionState): boolean {
  return (
    state === "connecting" ||
    state === "connected" ||
    state === "starting" ||
    state === "waiting"
  );
}

export function connectionStateAllowsSend(state: SessionConnectionState): boolean {
  return state === "connected";
}

const ALL_CONNECTION_STATES: SessionConnectionState[] = [
  "connecting",
  "connected",
  "starting",
  "waiting",
  "failed",
  "disposed",
];

export function assertConnectionState(value: SessionConnectionState): SessionConnectionState {
  if (!ALL_CONNECTION_STATES.includes(value)) {
    throw new Error(`Unknown connection state: ${String(value)}`);
  }
  return value;
}