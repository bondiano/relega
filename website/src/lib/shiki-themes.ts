import type { ThemeRegistration } from 'shiki';

/**
 * Relega Drafting Light — crisp archival drafting ink on warm limestone (#eae7dc).
 */
export const relegaLightTheme: ThemeRegistration = {
  name: 'relega-light',
  type: 'light',
  colors: {
    'editor.background': '#eae7dc',
    'editor.foreground': '#181a20',
  },
  tokenColors: [
    {
      scope: ['comment', 'punctuation.definition.comment', 'string.comment'],
      settings: { foreground: '#6d6b62', fontStyle: 'italic' },
    },
    {
      scope: [
        'keyword',
        'keyword.control',
        'keyword.operator.new',
        'storage.type',
        'storage.modifier',
      ],
      settings: { foreground: '#b53a18', fontStyle: 'bold' },
    },
    {
      scope: ['keyword.operator', 'punctuation', 'meta.brace'],
      settings: { foreground: '#53555b' },
    },
    {
      scope: ['entity.name.type', 'support.type', 'entity.other.inherited-class', 'storage.type.primitive'],
      settings: { foreground: '#146a5d' },
    },
    {
      scope: ['entity.name.function', 'support.function', 'meta.function-call entity.name.function'],
      settings: { foreground: '#1d4e89', fontStyle: 'bold' },
    },
    {
      scope: ['entity.name.function.macro', 'support.macro', 'meta.macro'],
      settings: { foreground: '#9d3224' },
    },
    {
      scope: ['string', 'string.quoted', 'punctuation.definition.string'],
      settings: { foreground: '#226546' },
    },
    {
      scope: ['constant.numeric', 'constant.language', 'constant.character', 'constant.other'],
      settings: { foreground: '#965c0a' },
    },
    {
      scope: ['variable.parameter', 'variable.other', 'entity.name.variable'],
      settings: { foreground: '#181a20' },
    },
    {
      scope: ['entity.other.attribute-name', 'meta.attribute', 'support.type.property-name'],
      settings: { foreground: '#965c0a' },
    },
    {
      scope: ['entity.name.tag', 'markup.heading'],
      settings: { foreground: '#1d4e89', fontStyle: 'bold' },
    },
    {
      scope: ['markup.inserted', 'diff.inserted'],
      settings: { foreground: '#146a5d' },
    },
    {
      scope: ['markup.deleted', 'diff.deleted'],
      settings: { foreground: '#b8332a' },
    },
  ],
};

/**
 * Relega Apparatus Dark — warm limestone & brass/vermilion/cobalt ink on matte charcoal (#191c22).
 */
export const relegaDarkTheme: ThemeRegistration = {
  name: 'relega-dark',
  type: 'dark',
  colors: {
    'editor.background': '#191c22',
    'editor.foreground': '#eae7dc',
  },
  tokenColors: [
    {
      scope: ['comment', 'punctuation.definition.comment', 'string.comment'],
      settings: { foreground: '#7c818a', fontStyle: 'italic' },
    },
    {
      scope: [
        'keyword',
        'keyword.control',
        'keyword.operator.new',
        'storage.type',
        'storage.modifier',
      ],
      settings: { foreground: '#e58e64' },
    },
    {
      scope: ['keyword.operator', 'punctuation', 'meta.brace'],
      settings: { foreground: '#9ea3ad' },
    },
    {
      scope: ['entity.name.type', 'support.type', 'entity.other.inherited-class', 'storage.type.primitive'],
      settings: { foreground: '#5cd0bc' },
    },
    {
      scope: ['entity.name.function', 'support.function', 'meta.function-call entity.name.function'],
      settings: { foreground: '#84b7f0', fontStyle: 'bold' },
    },
    {
      scope: ['entity.name.function.macro', 'support.macro', 'meta.macro'],
      settings: { foreground: '#f0826c' },
    },
    {
      scope: ['string', 'string.quoted', 'punctuation.definition.string'],
      settings: { foreground: '#9cd295' },
    },
    {
      scope: ['constant.numeric', 'constant.language', 'constant.character', 'constant.other'],
      settings: { foreground: '#e4b861' },
    },
    {
      scope: ['variable.parameter', 'variable.other', 'entity.name.variable'],
      settings: { foreground: '#eae7dc' },
    },
    {
      scope: ['entity.other.attribute-name', 'meta.attribute', 'support.type.property-name'],
      settings: { foreground: '#e4b861' },
    },
    {
      scope: ['entity.name.tag', 'markup.heading'],
      settings: { foreground: '#84b7f0', fontStyle: 'bold' },
    },
    {
      scope: ['markup.inserted', 'diff.inserted'],
      settings: { foreground: '#5cd0bc' },
    },
    {
      scope: ['markup.deleted', 'diff.deleted'],
      settings: { foreground: '#f0826c' },
    },
  ],
};
