import type { ThemeRegistrationRaw } from 'shiki';

function monochrome(type: 'light' | 'dark', ink: string, strong: string, muted: string): ThemeRegistrationRaw {
  return {
    name: `blerivo-${type}`,
    type,
    settings: [],
    colors: { 'editor.foreground': ink },
    tokenColors: [
      { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: muted, fontStyle: 'italic' } },
      {
        scope: ['keyword', 'storage', 'entity.name.function', 'support.function', 'entity.name.type', 'support.type'],
        settings: { foreground: strong },
      },
      { scope: ['string', 'constant', 'variable', 'punctuation'], settings: { foreground: ink } },
    ],
  };
}

export const codeThemes = {
  light: monochrome('light', '#2a2a2a', '#000000', '#6b6b6b'),
  dark: monochrome('dark', '#d4d4d4', '#ffffff', '#8f8f8f'),
};
