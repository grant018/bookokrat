/** Bounded LRU cache for in-flight and loaded chapter promises. */
import type { Chapter } from './api';

export class ChapterCache {
  private entries = new Map<number, Promise<Chapter>>();
  private readonly max: number;

  constructor(max = 8) {
    this.max = max;
  }

  has(index: number): boolean {
    return this.entries.has(index);
  }

  clear(): void {
    this.entries.clear();
  }

  getOrLoad(index: number, load: (index: number) => Promise<Chapter>): Promise<Chapter> {
    const existing = this.entries.get(index);
    if (existing) {
      this.entries.delete(index);
      this.entries.set(index, existing);
      return existing;
    }
    const promise = load(index);
    this.entries.set(index, promise);
    promise.catch(() => {
      if (this.entries.get(index) === promise) this.entries.delete(index);
    });
    if (this.entries.size > this.max) {
      const oldest = this.entries.keys().next().value;
      if (oldest !== undefined) this.entries.delete(oldest);
    }
    return promise;
  }
}
