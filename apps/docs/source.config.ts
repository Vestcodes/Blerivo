import { pageSchema } from 'fumadocs-core/source/schema';
import { defineConfig, defineDocs } from 'fumadocs-mdx/config';
import { z } from 'zod';
import { codeThemes } from './lib/code-themes';
import { remarkSideLabels } from './lib/remark-side-labels';

const effortSchema = z.object({
  complexity: z.number().int().min(1).max(5),
  clients: z.string(),
  time: z.string(),
});

export const docs = defineDocs({
  dir: 'content/docs',
  docs: {
    schema: pageSchema.extend({
      type: z.enum(['overview', 'guide', 'concept', 'reference']).optional(),
      effort: effortSchema.optional(),
    }),
    postprocess: { includeProcessedMarkdown: true },
  },
});

export default defineConfig({
  mdxOptions: {
    remarkPlugins: [remarkSideLabels],
    rehypeCodeOptions: { themes: codeThemes },
  },
});
