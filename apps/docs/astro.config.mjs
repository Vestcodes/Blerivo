// @ts-check
import starlight from '@astrojs/starlight';
import { defineConfig, fontProviders } from 'astro/config';

/** @param {'dark' | 'light'} type @param {string} ink @param {string} strong @param {string} muted */
const monochromeCodeTheme = (type, ink, strong, muted) => ({
  name: `blerivo-${type}`,
  type,
  colors: { 'editor.foreground': ink },
  tokenColors: [
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: muted, fontStyle: 'italic' } },
    {
      scope: ['keyword', 'storage', 'entity.name.function', 'support.function', 'entity.name.type', 'support.type'],
      settings: { foreground: strong },
    },
    { scope: ['string', 'constant', 'variable', 'punctuation'], settings: { foreground: ink } },
  ],
});

export default defineConfig({
  fonts: [
    {
      provider: fontProviders.fontshare(),
      name: 'Switzer',
      cssVariable: '--font-switzer',
      weights: [400, 500],
      styles: ['normal'],
    },
    {
      provider: fontProviders.google(),
      name: 'Fragment Mono',
      cssVariable: '--font-fragment-mono',
      weights: [400],
      styles: ['normal'],
    },
  ],
  integrations: [
    starlight({
      title: 'Blerivo',
      description: 'Docs for Blerivo, the open-source wearable connectivity framework.',
      logo: { light: './src/assets/mark-black.svg', dark: './src/assets/mark-white.svg' },
      favicon: '/favicon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/Vestcodes/Blerivo' }],
      editLink: { baseUrl: 'https://github.com/Vestcodes/Blerivo/edit/main/apps/docs/' },
      customCss: ['./src/styles/theme.css'],
      expressiveCode: {
        themes: [
          monochromeCodeTheme('dark', '#d6d6d6', '#ffffff', '#949494'),
          monochromeCodeTheme('light', '#2a2a2a', '#000000', '#5e5e5e'),
        ],
        useStarlightUiThemeColors: true,
        defaultProps: { wrap: true },
      },
      components: { Head: './src/components/Head.astro' },
      sidebar: [
        { label: 'Introduction', slug: 'introduction' },
        { label: 'Getting started', slug: 'getting-started' },
        { label: 'Concepts', items: [{ autogenerate: { directory: 'concepts' } }] },
        { label: 'SDK guides', items: [{ autogenerate: { directory: 'sdks' } }] },
        { label: 'Protocols', collapsed: true, items: [{ autogenerate: { directory: 'protocols' } }] },
        { label: 'Contributing', items: [{ autogenerate: { directory: 'contributing' } }] },
      ],
    }),
  ],
});
