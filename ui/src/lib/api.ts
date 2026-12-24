export class ApiError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

/** Kept for this address and port only, unlike a cookie. */
const TOKEN = 'haldir-token';
export const token = () => localStorage.getItem(TOKEN) ?? '';

async function send<T>(path: string, init?: RequestInit): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, { ...init, headers: { ...init?.headers, 'x-haldir-token': token() } });
  } catch (err) {
    if (err instanceof DOMException && err.name === 'AbortError') throw err;
    throw new ApiError(0, 'The dashboard stopped. Start haldir-dashboard again.');
  }
  if (response.status === 204) return undefined as T;
  const body = await response.json().catch(() => null);
  if (!response.ok) throw new ApiError(response.status, body?.error ?? `The dashboard answered ${response.status}.`);
  return body as T;
}

type Params = Record<string, string | number | null | undefined>;

export function get<T>(path: string, params: Params = {}, signal?: AbortSignal): Promise<T> {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) if (value != null && value !== '') query.set(key, String(value));
  return send<T>(query.size ? `${path}?${query}` : path, { signal });
}

export function post<T>(path: string, body: unknown): Promise<T> {
  return send<T>(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
}

/** Trades the one-time code in the address for a session, then removes it from the address. */
export async function openSession(): Promise<void> {
  const code = new URLSearchParams(location.hash.slice(1)).get('code');
  if (!code) return;
  history.replaceState(null, '', location.pathname);
  const session = await post<{ token: string }>('/api/session', { code });
  localStorage.setItem(TOKEN, session.token);
}
