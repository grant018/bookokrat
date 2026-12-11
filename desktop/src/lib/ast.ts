/** Pure helpers for traversing Bookokrat's EPUB chapter AST. */
import type { Inline, Node } from './api';

export function inlineWords(items: Inline[]): number {
  let n = 0;
  for (const item of items) {
    if (item.t === 'text') n += item.s.split(/\s+/).filter(Boolean).length;
    else if (item.t === 'link') n += inlineWords(item.children);
  }
  return n;
}

export function countWords(nodes: Node[]): number {
  let n = 0;
  for (const node of nodes) {
    switch (node.t) {
      case 'h':
      case 'p':
        n += inlineWords(node.text);
        break;
      case 'code':
        n += node.code.split(/\s+/).filter(Boolean).length;
        break;
      case 'quote':
      case 'epub':
        n += countWords(node.blocks);
        break;
      case 'list':
        for (const item of node.items) n += countWords(item.blocks);
        break;
      case 'dl':
        for (const item of node.items) {
          n += inlineWords(item.term);
          for (const def of item.defs) n += countWords(def);
        }
        break;
      case 'table':
        for (const row of [...(node.header ? [node.header] : []), ...node.rows]) {
          for (const cell of row) {
            n += cell.text ? inlineWords(cell.text) : countWords(cell.blocks ?? []);
          }
        }
        break;
    }
  }
  return n;
}
