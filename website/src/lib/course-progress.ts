export interface CourseProgressState {
  version: 1;
  actors: {
    completed: string[];
    quizScores: Record<string, number>;
  };
  distributed: {
    completed: string[];
  };
  observer: {
    completed: string[];
    diagnosed: string[];
  };
}

export const PROGRESS_STORAGE_KEY = 'relega.courses.v1';
export const PROGRESS_EVENT = 'relega:course-progress';

export const COURSE_TOTALS = {
  actors: 10,
  distributed: 6,
  observer: 10,
} as const;

function emptyState(): CourseProgressState {
  return {
    version: 1,
    actors: { completed: [], quizScores: {} },
    distributed: { completed: [] },
    observer: { completed: [], diagnosed: [] },
  };
}

function uniqueStrings(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item === 'string' && item.length > 0 && !seen.has(item)) {
      seen.add(item);
      out.push(item);
    }
  }
  return out;
}

function numericMap(raw: unknown): Record<string, number> {
  if (!raw || typeof raw !== 'object') return {};
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof v === 'number' && Number.isFinite(v)) {
      out[k] = v;
    }
  }
  return out;
}

export function readCourseProgress(): CourseProgressState {
  if (typeof window === 'undefined') return emptyState();
  try {
    const raw = window.localStorage.getItem(PROGRESS_STORAGE_KEY);
    if (!raw) return emptyState();
    const parsed = JSON.parse(raw) as Partial<CourseProgressState>;
    return {
      version: 1,
      actors: {
        completed: uniqueStrings(parsed.actors?.completed),
        quizScores: numericMap(parsed.actors?.quizScores),
      },
      distributed: {
        completed: uniqueStrings(parsed.distributed?.completed),
      },
      observer: {
        completed: uniqueStrings(parsed.observer?.completed),
        diagnosed: uniqueStrings(parsed.observer?.diagnosed),
      },
    };
  } catch {
    return emptyState();
  }
}

function writeCourseProgress(state: CourseProgressState): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(PROGRESS_STORAGE_KEY, JSON.stringify(state));
  } catch {
    // Ignore storage quota or private-mode errors.
  }
  window.dispatchEvent(new CustomEvent<CourseProgressState>(PROGRESS_EVENT, { detail: state }));
}

export function markActorLessonComplete(slug: string, quizScore?: number): CourseProgressState {
  const state = readCourseProgress();
  if (!state.actors.completed.includes(slug)) {
    state.actors.completed.push(slug);
  }
  if (typeof quizScore === 'number') {
    const prev = state.actors.quizScores[slug] ?? 0;
    state.actors.quizScores[slug] = Math.max(prev, quizScore);
  }
  writeCourseProgress(state);
  return state;
}

export function toggleDistributedLessonComplete(id: string, done?: boolean): CourseProgressState {
  const state = readCourseProgress();
  const has = state.distributed.completed.includes(id);
  const next = done ?? !has;
  if (next && !has) {
    state.distributed.completed.push(id);
  } else if (!next && has) {
    state.distributed.completed = state.distributed.completed.filter((item) => item !== id);
  }
  writeCourseProgress(state);
  return state;
}

export function markObserverCaseComplete(
  caseId: string,
  rootCauseDiagnosed = false,
): CourseProgressState {
  const state = readCourseProgress();
  if (!state.observer.completed.includes(caseId)) {
    state.observer.completed.push(caseId);
  }
  if (rootCauseDiagnosed && !state.observer.diagnosed.includes(caseId)) {
    state.observer.diagnosed.push(caseId);
  }
  writeCourseProgress(state);
  return state;
}

export function markObserverRootCauseDiagnosed(caseId: string): CourseProgressState {
  const state = readCourseProgress();
  if (!state.observer.diagnosed.includes(caseId)) {
    state.observer.diagnosed.push(caseId);
  }
  writeCourseProgress(state);
  return state;
}

export function resetAllCourseProgress(): CourseProgressState {
  const state = emptyState();
  writeCourseProgress(state);
  return state;
}

export function progressSummary(state = readCourseProgress()) {
  const actorsDone = Math.min(state.actors.completed.length, COURSE_TOTALS.actors);
  const distributedDone = Math.min(state.distributed.completed.length, COURSE_TOTALS.distributed);
  const observerDone = Math.min(state.observer.completed.length, COURSE_TOTALS.observer);
  const totalDone = actorsDone + distributedDone + observerDone;
  const totalSteps = COURSE_TOTALS.actors + COURSE_TOTALS.distributed + COURSE_TOTALS.observer;
  return {
    actorsDone,
    distributedDone,
    observerDone,
    totalDone,
    totalSteps,
  };
}
