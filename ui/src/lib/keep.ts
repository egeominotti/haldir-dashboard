/** What the browser remembers. With site data blocked it throws, and then nothing is remembered. */
const memory = new Map<string, string>();
export const store = {
  get(key: string): string | null {
    try {
      return localStorage.getItem(key);
    } catch {
      return memory.get(key) ?? null;
    }
  },
  set(key: string, value: string) {
    memory.set(key, value);
    try {
      localStorage.setItem(key, value);
    } catch { /* It lasts until the page is closed. */ }
  },
};
