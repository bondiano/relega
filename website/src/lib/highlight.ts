import { createHighlighter, type Highlighter } from 'shiki';
import { relegaDarkTheme, relegaLightTheme } from './shiki-themes';

let highlighterPromise: Promise<Highlighter> | undefined;

function getHighlighter(): Promise<Highlighter> {
  if (!highlighterPromise) {
    highlighterPromise = createHighlighter({
      themes: [relegaLightTheme, relegaDarkTheme],
      langs: ['rust', 'python', 'ts', 'json', 'toml', 'bash'],
    });
  }
  return highlighterPromise;
}

export async function highlightCode(
  code: string,
  lang: 'rust' | 'python' | 'ts' | 'json' | 'toml' | 'bash',
  focusLines: number[] = []
): Promise<string> {
  const highlighter = await getHighlighter();
  const focusSet = new Set(focusLines);

  const html = highlighter.codeToHtml(code.trimEnd(), {
    lang,
    themes: {
      light: 'relega-light',
      dark: 'relega-dark',
    },
    defaultColor: false,
    transformers: [
      {
        line(node, line) {
          if (focusSet.has(line)) {
            this.addClassToHast(node, 'is-focus');
          }
        },
      },
    ],
  });

  return html;
}
