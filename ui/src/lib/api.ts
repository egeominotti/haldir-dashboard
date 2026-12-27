import { store } from './keep';

export class ApiError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
  }
}

/** Kept for this address and port only, unlike a cookie. */
const TOKEN = 'haldir-token';
export const token = () => store.get(TOKEN) ?? '';
export const isSession = (key: string | null) => key === TOKEN;

async function ask(path: string, init?: RequestInit): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(path, { ...init, headers: { ...init?.headers, 'x-haldir-token': token() } });
  } catch (err) {
    if (err instanceof DOMException && err.name === 'AbortError') throw err;
    throw new ApiError(0, 'The dashboard stopped. Start haldir-dashboard again.');
  }
  if (response.ok) return response;
  const body = await response.json().catch(() => null);
  throw new ApiError(response.status, body?.error ?? `The dashboard answered ${response.status}.`);
}

async function send<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await ask(path, init);
  return (response.status === 204 ? undefined : await response.json()) as T;
}

type Params = Record<string, string | number | null | undefined>;

function address(path: string, params: Params): string {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) if (value != null && value !== '') query.set(key, String(value));
  return query.size ? `${path}?${query}` : path;
}

export const get = <T>(path: string, params: Params = {}, signal?: AbortSignal) => send<T>(address(path, params), { signal });

const write = (method: string) => <T>(path: string, body?: unknown) =>
  send<T>(path, { method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
export const post = write('POST');
export const put = write('PUT');
export const remove = write('DELETE');

export const text = async (path: string, params: Params = {}) => (await ask(address(path, params))).text();

/** Saves an answer as a file. A plain link cannot carry the token. */
export async function save(name: string, path: string, params: Params = {}): Promise<void> {
  const link = document.createElement('a');
  link.href = URL.createObjectURL(await (await ask(address(path, params))).blob());
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
}

export const explain = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Trades the one-time code in the address for a session, then removes it from the address. */
export async function openSession(): Promise<void> {
  const code = new URLSearchParams(location.hash.slice(1)).get('code');
  if (!code) return;
  history.replaceState(null, '', location.pathname);
  const session = await post<{ token: string }>('/api/session', { code });
  store.set(TOKEN, session.token);
}
