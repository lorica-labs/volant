// The two measured workloads of the performance page in the documentation, where the configuration
// and the recipes that reproduce them are described. Update both together, and public/og.png, the
// share picture, which shows the roles workload. The name and detail of
// each workload are in the site strings (`performance.workloads` in src/i18n/ui/en.ts), by id.
export const measuredOn = '2026-12-19';
export const reference = 'ansible-core 2.22.1';

export interface Workload {
  id: 'roles' | 'k3s';
  /** Median of three timed passes, in seconds. */
  volant: number;
  ansible: number;
  recipe: string;
}

export const workloads: Workload[] = [
  {
    id: 'roles',
    volant: 0.506,
    ansible: 30.948,
    recipe: 'just bench',
  },
  {
    id: 'k3s',
    volant: 24.956,
    ansible: 52.669,
    recipe: 'just bench-k3s',
  },
];

export const ratio = (w: Workload) => w.ansible / w.volant;

const roles = workloads[0];
/** The words of the share picture, for the pages that declare it. */
export const shareAlt = `Volant runs four Galaxy roles in ${roles.volant} s where ansible-core takes ${roles.ansible} s.`;
