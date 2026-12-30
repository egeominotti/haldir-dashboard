/**
 * Configurations being edited, one for each node. They outlive the screen and a lost connection.
 * Kept in memory only: a configuration can hold what should not stay in the browser.
 */
import { explain, get, post } from './api';
import type { ConfigFile, Form, SettingValue } from './types';

export class Draft {
  /** The file as it was read, or `null` when there is nothing yet. */
  file = $state.raw<ConfigFile | null>(null);
  /** When it was read, by the clock of the browser. */
  at = $state(0);
  text = $state('');
  values = $state.raw<Record<string, SettingValue> | null>(null);
  /** Why the text cannot be shown as settings. */
  problem = $state<string | null>(null);
  error = $state<string | null>(null);
  /** The node has another file by now than the one these changes were made on. */
  outdated = $state(false);
  /** The text sent to the node last: finding it there is no news. */
  tried: string | null = null;
  #turn = 0;
  #last: Promise<unknown> = Promise.resolve();

  constructor(readonly node: string) {}

  /** Not a `$derived`: that would end with the screen that first asked for this draft. */
  get changed() {
    return this.file !== null && this.text !== this.file.text;
  }

  /** Reads the file from the node in place of `was`. What is typed in the meantime stays. */
  async read(was = this.text) {
    const turn = ++this.#turn;
    this.error = null;
    try {
      const file = await get<ConfigFile>(`/api/nodes/${encodeURIComponent(this.node)}/config`);
      if (turn !== this.#turn) return;
      const text = plain(file.text);
      const mine = this.text !== was && this.text !== text;
      // Typed on the file from before: applied to the new one it would undo what somebody else did.
      this.outdated = mine && this.file !== null && this.file.base !== file.base && text !== was && text !== this.tried;
      if (this.outdated) return;
      // Windows line ends: the browser drops them, `sent` puts them back.
      this.file = { ...file, text, crlf: file.text.includes('\r\n') };
      this.at = Date.now();
      if (!mine) this.#show(file);
    } catch (err) {
      if (turn === this.#turn) this.error = explain(err);
    }
  }
  /** Looks at the file again. Changes that were not applied stay, unless the node has them already. */
  refresh() {
    return this.read(this.file?.text);
  }

  /** Changes settings, or only reads the text again when there are none. False when that failed. */
  set(changes: Record<string, SettingValue> = {}): Promise<boolean> {
    // One after the other: each starts from the text that the one before it left.
    const done = this.#last.then(() => this.#set(changes));
    this.#last = done;
    return done;
  }
  async #set(changes: Record<string, SettingValue>) {
    try {
      let text: string, form: Form;
      do {
        text = this.text;
        form = await post<Form>('/api/config/edit', { text, changes });
        // Typed or read in the meantime: the same change goes on the new text.
      } while (this.text !== text);
      this.error = null;
      this.#show(form);
      return true;
    } catch (err) {
      this.error = explain(err);
      return false;
    }
  }
  /** Reads the file again and repeats the changed settings on it. */
  async again() {
    // In the file view the values are older than the text.
    await this.set();
    if (this.problem) this.error = this.problem;
    if (this.error) return;
    const [was, mine] = [this.file?.values ?? {}, this.values];
    if (!mine) return;
    const same = (a: SettingValue | undefined, b: SettingValue | undefined) => JSON.stringify(a) === JSON.stringify(b);
    const names = [...new Set([...Object.keys(was), ...Object.keys(mine)])].filter((name) => !same(was[name], mine[name]));
    await this.read();
    if (!this.error) await this.set(Object.fromEntries(names.map((name) => [name, mine[name] ?? null])));
  }
  #show(form: Form) {
    this.text = plain(form.text);
    this.values = form.values;
    this.problem = form.problem;
  }

  /** The text as the node should get it. */
  get sent() {
    return this.file?.crlf ? this.text.replaceAll('\n', '\r\n') : this.text;
  }
}
const plain = (text: string) => text.replaceAll('\r\n', '\n');

class Drafts {
  #all = new Map<string, Draft>();

  of(node: string): Draft {
    let draft = this.#all.get(node);
    if (!draft) this.#all.set(node, (draft = new Draft(node)));
    return draft;
  }
  /** Nodes with changes that nobody applied. */
  get waiting() {
    return [...this.#all.values()].filter((d) => d.changed).map((d) => d.node);
  }
}
export const drafts = new Drafts();
addEventListener('beforeunload', (e) => {
  if (drafts.waiting.length) e.preventDefault();
});
