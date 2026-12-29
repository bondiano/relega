import { ACTORS_LESSONS_PART1 } from './lessons-part1';
import { ACTORS_LESSONS_PART2 } from './lessons-part2';
import type { ActorLesson } from './types';

export type { ActorLesson, ActorLessonCopy, LessonCodeBlock, LessonSection, QuizQuestion } from './types';
export { pickLessonCopy } from './types';

export const ACTORS_LESSONS: ActorLesson[] = [
  ...ACTORS_LESSONS_PART1,
  ...ACTORS_LESSONS_PART2,
];

export function getActorLesson(slug: string): ActorLesson | undefined {
  return ACTORS_LESSONS.find((lesson) => lesson.slug === slug);
}
