// A plugin reload or daemon restart fails calls for a moment: the plugin is gone until it is
// ready again, or the socket drops. Those failures retry until the plugin is back; others
// keep the query's usual retry count.
const RELOADING =
  /Plugin is not available|Plugin stopped|Plugin process exited|exited during initialization|Plugin request canceled|Plugin start cancelled|did not initialize|DaemonConnectionError|DAEMON_CONNECTION_LOST/;
const MAX_RELOAD_RETRIES = 40;

export function reloading(error: unknown): boolean {
  if (!(error instanceof Error)) return RELOADING.test(String(error));
  const code = (error as { code?: unknown }).code;
  return RELOADING.test(`${error.name} ${error.message} ${typeof code === "string" ? code : ""}`);
}

// react-query `retry` and `retryDelay` for a query: `otherRetries` for ordinary failures.
export function reloadRetry(otherRetries: number) {
  return {
    retry: (failures: number, error: Error) =>
      reloading(error) ? failures < MAX_RELOAD_RETRIES : failures < otherRetries,
    retryDelay: (attempt: number) => Math.min(500 * 2 ** attempt, 5000),
  };
}
