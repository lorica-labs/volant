// The planned milestones, read from the roadmap page of the documentation at build time.
import page from '../content/docs/docs/project/roadmap.md?raw';

export interface Milestone {
  name: string;
  milestone: string;
  brings: string;
}

const strip = (cell: string) => cell.replace(/`([^`]*)`/g, '$1').trim();

export const planned: Milestone[] = page
  .split('\n')
  .map((line) => line.match(/^\| \[([^\]]+)\]\(([^)]+\/milestone\/\d+)\) \| (.+) \|$/))
  .filter((m): m is RegExpMatchArray => m !== null)
  .map(([, name, milestone, brings]) => ({ name, milestone, brings: strip(brings) }));
