export const RELEASE_VELOCITY_WINDOW_MS = 100;

export function releaseVelocity(samples: ReadonlyArray<{ t: number; x: number }>, now: number, windowMs = RELEASE_VELOCITY_WINDOW_MS): number {
  const cutoff = now - windowMs;
  const windowed = samples.filter((sample) => sample.t >= cutoff);
  if (windowed.length < 2) {
    return 0;
  }
  const first = windowed[0];
  const last = windowed[windowed.length - 1];
  const deltaTime = Math.max(1, last.t - first.t);
  return (last.x - first.x) / deltaTime;
}
