import { store } from './keep';

type Choice = 'dark' | 'light' | 'auto';
const NEXT: Record<Choice, Choice> = { dark: 'light', light: 'auto', auto: 'dark' };
const system = matchMedia('(prefers-color-scheme: light)');
const saved = store.get('theme');
/** `auto` follows the system. Dark is what a new visitor gets. */
export const theme = $state<{ choice: Choice; name: 'dark' | 'light' }>({ choice: saved === 'light' || saved === 'auto' ? saved : 'dark', name: 'dark' });
export const nextTheme = () => NEXT[theme.choice];

function show() {
  theme.name = theme.choice === 'auto' ? (system.matches ? 'light' : 'dark') : theme.choice;
  document.documentElement.dataset.theme = theme.name;
}
show();
system.addEventListener('change', show);

export function changeTheme(choice: Choice) {
  theme.choice = choice;
  store.set('theme', choice);
  show();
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
