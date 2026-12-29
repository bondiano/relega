import type { ActorsLabId } from '../actors-labs';
import type { LayerTrack, Locale } from '../site';

export interface LessonCodeBlock {
  title: string;
  lang: 'rust' | 'json' | 'toml';
  code: string;
}

export interface LessonSection {
  heading: string;
  paragraphs: string[];
  bullets?: string[];
  callout?: {
    label: string;
    text: string;
  };
}

export interface QuizQuestion {
  id: string;
  prompt: string;
  options: string[];
  correctIndex: number;
  explanation: string;
}

export interface ActorLessonCopy {
  title: string;
  shortTitle: string;
  summary: string;
  duration: string;
  sections: LessonSection[];
  codeBlocks: LessonCodeBlock[];
  labTitle?: string;
  labIntro?: string;
  quiz: QuizQuestion[];
}

export interface ActorLesson {
  num: string;
  slug: string;
  layer: LayerTrack;
  lab?: ActorsLabId;
  docSlug?: string;
  en: ActorLessonCopy;
  ru: ActorLessonCopy;
}

export function pickLessonCopy(lesson: ActorLesson, locale: Locale): ActorLessonCopy {
  return locale === 'ru' ? lesson.ru : lesson.en;
}
