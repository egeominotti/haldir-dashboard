import { store } from './keep';

type Theme = 'dark' | 'light';
export const theme = $state<{ name: Theme }>({ name: store.get('theme') === 'light' ? 'light' : 'dark' });
document.documentElement.dataset.theme = theme.name;

export function toggleTheme() {
  theme.name = theme.name === 'dark' ? 'light' : 'dark';
  document.documentElement.dataset.theme = theme.name;
  store.set('theme', theme.name);
}

export type Ink = Record<'bg' | 'panel' | 'panel2' | 'line' | 'line2' | 'ink' | 'body' | 'muted' | 'dim' | 'ok' | 'warn' | 'crit', string>;
/** Current colours for canvas drawing. Depends on the theme, so effects that use it redraw. */
export function inks(): Ink {
  void theme.name;
  const css = getComputedStyle(document.documentElement);
  const names = ['bg', 'panel', 'panel2', 'line', 'line2', 'ink', 'body', 'muted', 'dim', 'ok', 'warn', 'crit'] as const;
  return Object.fromEntries(names.map((n) => [n, css.getPropertyValue(`--${n}`).trim()])) as Ink;
}
export const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
