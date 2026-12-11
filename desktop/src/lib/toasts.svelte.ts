/** Reactive status-bar toast and undo state. */

export type ToastMessage = {
  text: string;
  error: boolean;
  undo?: () => Promise<void>;
};

export class Toasts {
  current = $state<ToastMessage | null>(null);
  /** Recorded messages when a replay script is active; null otherwise. */
  recorded: { text: string; error: boolean }[] | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;

  show(text: string, error = false, undo?: () => Promise<void>) {
    this.current = { text, error, undo };
    this.recorded?.push({ text, error });
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.current = null;
    }, undo ? 7000 : 4000);
  }

  clear() {
    clearTimeout(this.timer);
    this.current = null;
  }

  async runUndo() {
    const fn = this.current?.undo;
    if (!fn) return;
    this.clear();
    try {
      await fn();
    } catch (e) {
      this.show(String(e), true);
    }
  }
}
