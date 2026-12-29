import type { ThemeRegistration } from 'shiki';

/**
 * Relega Light — high-contrast drafting ink on crisp Atlas paper (#f8faff).
 * Uses the five Relega Atlas layer hues for semantic syntax roles.
 */
export const relegaLightTheme: ThemeRegistration = {
  name: 'relega-light',
  type: 'light',
  colors: {
    'editor.background': '#f8faff',
    'editor.foreground': '#161d2e',
  },
  tokenColors: [
    {
      scope: ['comment', 'punctuation.definition.comment', 'string.comment'],
      settings: { foreground: '#637189', fontStyle: 'italic' },
    },
    {
      scope: [
        'keyword',
        'keyword.control',
        'keyword.operator.new',
        'storage.type',
        'storage.modifier',
      ],
      settings: { foreground: '#6736bc' },
    },
    {
      scope: ['keyword.operator', 'punctuation', 'meta.brace'],
      settings: { foreground: '#4a5872' },
    },
    {
      scope: ['entity.name.type', 'support.type', 'entity.other.inherited-class', 'storage.type.primitive'],
      settings: { foreground: '#006b5d' },
    },
    {
      scope: ['entity.name.function', 'support.function', 'meta.function-call entity.name.function'],
      settings: { foreground: '#1c53cf', fontStyle: 'bold' },
    },
    {
      scope: ['entity.name.function.macro', 'support.macro', 'meta.macro'],
      settings: { foreground: '#b5224c' },
    },
    {
      scope: ['string', 'string.quoted', 'punctuation.definition.string'],
      settings: { foreground: '#0c704e' },
    },
    {
      scope: ['constant.numeric', 'constant.language', 'constant.character', 'constant.other'],
      settings: { foreground: '#9b4b00' },
    },
    {
      scope: ['variable.parameter', 'variable.other', 'entity.name.variable'],
      settings: { foreground: '#161d2e' },
    },
    {
      scope: ['entity.other.attribute-name', 'meta.attribute', 'support.type.property-name'],
      settings: { foreground: '#9b4b00' },
    },
    {
      scope: ['entity.name.tag', 'markup.heading'],
      settings: { foreground: '#1c53cf', fontStyle: 'bold' },
    },
    {
      scope: ['markup.inserted', 'diff.inserted'],
      settings: { foreground: '#0c704e' },
    },
    {
      scope: ['markup.deleted', 'diff.deleted'],
      settings: { foreground: '#b5224c' },
    },
  ],
};

/**
 * Relega Dark — crisp luminous engineering ink on cosmic navy-slate (#121b30).
 */
export const relegaDarkTheme: ThemeRegistration = {
  name: 'relega-dark',
  type: 'dark',
  colors: {
    'editor.background': '#121b30',
    'editor.foreground': '#eef2fb',
  },
  tokenColors: [
    {
      scope: ['comment', 'punctuation.definition.comment', 'string.comment'],
      settings: { foreground: '#7c8fae', fontStyle: 'italic' },
    },
    {
      scope: [
        'keyword',
        'keyword.control',
        'keyword.operator.new',
        'storage.type',
        'storage.modifier',
      ],
      settings: { foreground: '#c4abff' },
    },
    {
      scope: ['keyword.operator', 'punctuation', 'meta.brace'],
      settings: { foreground: '#9fb0cc' },
    },
    {
      scope: ['entity.name.type', 'support.type', 'entity.other.inherited-class', 'storage.type.primitive'],
      settings: { foreground: '#5be0cb' },
    },
    {
      scope: ['entity.name.function', 'support.function', 'meta.function-call entity.name.function'],
      settings: { foreground: '#8ab8ff', fontStyle: 'bold' },
    },
    {
      scope: ['entity.name.function.macro', 'support.macro', 'meta.macro'],
      settings: { foreground: '#ff96b0' },
    },
    {
      scope: ['string', 'string.quoted', 'punctuation.definition.string'],
      settings: { foreground: '#72e0b6' },
    },
    {
      scope: ['constant.numeric', 'constant.language', 'constant.character', 'constant.other'],
      settings: { foreground: '#ffc46b' },
    },
    {
      scope: ['variable.parameter', 'variable.other', 'entity.name.variable'],
      settings: { foreground: '#eef2fb' },
    },
    {
      scope: ['entity.other.attribute-name', 'meta.attribute', 'support.type.property-name'],
      settings: { foreground: '#ffc46b' },
    },
    {
      scope: ['entity.name.tag', 'markup.heading'],
      settings: { foreground: '#8ab8ff', fontStyle: 'bold' },
    },
    {
      scope: ['markup.inserted', 'diff.inserted'],
      settings: { foreground: '#72e0b6' },
    },
    {
      scope: ['markup.deleted', 'diff.deleted'],
      settings: { foreground: '#ff96b0' },
    },
  ],
};
