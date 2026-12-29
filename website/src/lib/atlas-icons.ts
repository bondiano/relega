export const ATLAS_GLYPHS: Record<string, string> = {
  layers: '<path d="m3 7 9-5 9 5-9 5zM3 12l9 5 9-5M3 17l9 5 9-5"/>',
  route:
    '<circle cx="5" cy="5" r="2.5"/><circle cx="19" cy="19" r="2.5"/><path d="M8 5h9a3.5 3.5 0 0 1 0 7H7a3.5 3.5 0 0 0 0 7h9"/>',
  checks: '<path d="m12 2 8 3v6c0 5-3 8-8 11-5-3-8-6-8-11V5z"/><path d="m8 12 3 3 5-6"/>',
  search: '<circle cx="10.5" cy="10.5" r="7"/><path d="m16 16 5 5"/>',
  close: '<path d="m6 6 12 12M6 18 18 6"/>',
  play: '<path fill="currentColor" stroke="none" d="M5 4.2a1.8 1.8 0 0 1 2.8-1.5l12.1 7.8a1.8 1.8 0 0 1 0 3L7.8 21.3A1.8 1.8 0 0 1 5 19.8Z"/>',
  pause: '<path stroke-width="4" d="M7.5 5v14m9-14v14"/>',
  right: '<path d="m9 6 6 6-6 6"/>',
  left: '<path d="m15 6-6 6 6 6"/>',
  arrow: '<path d="M4 12h16m-7-7 7 7-7 7"/>',
  back: '<path d="M20 12H4m7-7-7 7 7 7"/>',
  plus: '<path d="M5 12h14M12 5v14"/>',
  minus: '<path d="M5 12h14"/>',
  expand: '<path d="M4 9V4h5m6 0h5v5M4 15v5h5m6 0h5v-5"/>',
  collapse: '<path d="M9 4v5H4m16 0h-5V4m0 16v-5h5M4 15h5v5"/>',
  network:
    '<rect x="9" y="2" width="6" height="6" rx="1.5"/><rect x="2" y="16" width="6" height="6" rx="1.5"/><rect x="16" y="16" width="6" height="6" rx="1.5"/><path d="M12 8v4m-7 4v-4h14v4"/>',
  laptop: '<rect x="4" y="4" width="16" height="12" rx="2"/><path d="M2 19h20"/>',
  core: '<path d="m12 2 9 5v10l-9 5-9-5V7zM3 7l9 5 9-5m-9 5v10"/>',
  database:
    '<ellipse cx="12" cy="5.5" rx="8" ry="3.5"/><path d="M4 5.5v13c0 4.5 16 4.5 16 0v-13M4 12c0 4.5 16 4.5 16 0"/>',
  chip: '<rect x="5" y="5" width="14" height="14" rx="2"/><rect x="9" y="9" width="6" height="6" rx="1"/><path d="M9 2v3m6-3v3m-6 14v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3"/>',
  send: '<path d="M21 3 3 10.5l7.8 2.7L13.5 21 21 3Zm0 0L10.8 13.2"/>',
  runtime: '<path d="M3 12h4l3-9 4 18 3-9h4"/>',
  file: '<path d="M5 2h9l5 5v15H5zM14 2v6h5M9 12h6m-6 5h4"/>',
  code: '<path d="m7 7-5 5 5 5m10-10 5 5-5 5M14 4l-4 16"/>',
  open: '<path d="M13 5h6v6m0-6L7 17"/>',
  copy: '<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M15 5V3H4v12h1"/>',
  repeat: '<path d="M4 10a8 8 0 1 1 1 7M4 4v6h6"/>',
  warning: '<path d="M12 3 2 20h20zM12 9v4m0 3v.1"/>',
  cursor: '<path d="m4 3 16 8-7 2-2 7z"/>',
};

export function atlasIcon(name: string, size = 20): string {
  return `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ATLAS_GLYPHS[name] ?? ''}</svg>`;
}
