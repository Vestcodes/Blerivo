import type { Heading, Root } from 'mdast';
import { visit } from 'unist-util-visit';

const SIDE_LABEL = /\s*\[([^\]]+)\]\s*$/;

/** `## Build the bindings [Terminal]` keeps its text and id clean and carries the label as `data-side-label`. */
export function remarkSideLabels() {
  return (tree: Root) => {
    visit(tree, 'heading', (heading: Heading) => {
      const last = heading.children.at(-1);
      const match = last?.type === 'text' ? SIDE_LABEL.exec(last.value) : null;
      if (!last || last.type !== 'text' || !match) return;
      last.value = last.value.slice(0, match.index);
      heading.data = {
        ...heading.data,
        hProperties: { ...heading.data?.hProperties, 'data-side-label': match[1] },
      };
    });
  };
}
