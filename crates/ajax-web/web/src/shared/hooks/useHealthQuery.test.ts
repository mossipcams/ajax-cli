import { describe, it, expect, vi, afterEach } from "vitest";
import { fetchHealthStatus } from "../lib/api";

type FetchMock = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response> | Response;

function mockFetch(impl: FetchMock) {
  const mock = vi.fn(impl);
  vi.stubGlobal("fetch", mock);
  return mock;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

const report = {
  healthy: true,
  stages: [
    {
      name: "create" as const,
      budget_ms: 1000,
      count: 2,
      last_ms: 120,
      p50_ms: 110,
      p95_ms: 150,
      failures: 0,
      unhealthy: false,
      reason: null,
      worst: { handle: "web/x", ms: 150, ok: true, at_unix_ms: 1700000000000 },
    },
  ],
  api: [{ group: "tasks", count: 3, p50_ms: 12, p95_ms: 40, errors: 0, unhealthy: false }],
};

describe("fetchHealthStatus", () => {
  it("requests /api/health/status and returns the parsed report", async () => {
    const fetchMock = mockFetch(() => json(report));
    const result = await fetchHealthStatus();
    expect(fetchMock.mock.calls[0]?.[0]).toBe("/api/health/status");
    expect(result.report).toEqual(report);
  });

  it("measures rttMs as a non-negative integer", async () => {
    mockFetch(() => json(report));
    const result = await fetchHealthStatus();
    expect(Number.isInteger(result.rttMs)).toBe(true);
    expect(result.rttMs).toBeGreaterThanOrEqual(0);
  });
});