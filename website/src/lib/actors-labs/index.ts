import type { Locale } from '../site';
import { mountConcurrencyMatrixLab } from './concurrency-matrix';
import { mountHashRingLab } from './hashring-lab';
import { mountMailboxLab } from './mailbox-lab';
import { mountOutboxLab } from './outbox-lab';
import { mountQuarantineLab } from './quarantine-lab';

export type ActorsLabId = 'mailbox' | 'quarantine' | 'outbox' | 'hashring' | 'matrix';

export function mountActorsLab(labId: ActorsLabId, container: HTMLElement, locale: Locale): void {
  switch (labId) {
    case 'mailbox':
      mountMailboxLab(container, locale);
      break;
    case 'quarantine':
      mountQuarantineLab(container, locale);
      break;
    case 'outbox':
      mountOutboxLab(container, locale);
      break;
    case 'hashring':
      mountHashRingLab(container, locale);
      break;
    case 'matrix':
      mountConcurrencyMatrixLab(container, locale);
      break;
  }
}
