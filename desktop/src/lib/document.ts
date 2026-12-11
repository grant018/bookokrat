/** Formal interface shared by `Reader.svelte` (EPUB) and `PdfView.svelte` (PDF/DjVu). */
import type { Annotation } from './api';

export interface DocumentController {
  pin(): () => void;
  annotationAt(point?: { x: number; y: number }): Annotation | undefined;
  selectionBox(): DOMRect | null;
  clearSelection(): void;
  selectedText(): string | null;
  selectionContext(): { before: string; after: string } | null;
  selectWordAt(x: number, y: number): string | null;
  vimKey(token: string): boolean;
  vimAction(action: string): boolean;
  holdScroll(direction: 1 | -1): void;
  releaseScroll(): void;
  scrollPages(amount: number): void;
  toTop(): void;
  toBottom(): void;
}
