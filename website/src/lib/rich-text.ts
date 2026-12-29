export function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

/**
 * Escapes HTML (preserving Rust generics like Vec<Action> and Grant<T>)
 * and renders `backtick` spans as precision inline code chips.
 */
export function formatRichText(s: string): string {
  return escapeHtml(s).replace(/`([^`]+)`/g, '<code class="inline-code">$1</code>');
}
