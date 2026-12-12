// @ts-check
import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';
import starlight from '@astrojs/starlight';
import mermaid from 'astro-mermaid';
import starlightChangelogs from 'starlight-changelogs';
import starlightLinksValidator from 'starlight-links-validator';
import starlightLlmsTxt from 'starlight-llms-txt';
import starlightScrollToTop from 'starlight-scroll-to-top';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { sep } from 'node:path';
import { shareAlt } from './src/lib/bench.ts';
import { locales } from './src/i18n/locales.ts';
import { translateSidebar } from './src/i18n/sidebar.ts';
import { anchorMap, staleTranslations } from './src/i18n/source-hash.mjs';

const repo = 'https://github.com/lorica-labs/volant';
// The header shows the release the documentation describes, read from the workspace manifest.
const version = readFileSync(new URL('../Cargo.toml', import.meta.url), 'utf8').match(/^version = "(.+)"$/m)[1];

// The documentation used to live at the root of the site. Every page it had there redirects to the
// same page under /docs/, and the pages merged since then redirect to the page that holds them now.
const docsDir = new URL('./src/content/docs/docs/', import.meta.url);
const docFiles = readdirSync(docsDir, { recursive: true })
  .map((file) => String(file).split(sep).join('/'))
  .filter((file) => /\.mdx?$/.test(file));
const moved = Object.fromEntries(
  docFiles
    .filter((file) => file !== 'index.mdx')
    .map((file) => file.replace(/\.mdx?$/, ''))
    .map((page) => [`/${page}`, `/docs/${page}/`]),
);
const merged = {
  '/start/why': '/docs/',
  '/playbooks/serial': '/docs/playbooks/how-a-play-runs/',
  '/playbooks/includes': '/docs/playbooks/roles/',
  '/playbooks/handlers': '/docs/playbooks/blocks/',
  '/playbooks/meta': '/docs/playbooks/delegation/',
  '/playbooks/environment': '/docs/playbooks/delegation/',
  '/playbooks/tags': '/docs/playbooks/check-and-diff/',
  '/playbooks/preflight': '/docs/internals/preflight/',
  '/variables/facts': '/docs/variables/precedence/',
  '/variables/python-helper': '/docs/variables/templating/',
  '/variables/trust': '/docs/variables/templating/',
  '/hosts/fact-cache': '/docs/hosts/inventories/',
  '/hosts/become': '/docs/hosts/connections/',
  '/reference/action-plugins': '/docs/internals/action-plugins/',
  '/changelog': '/docs/changelog/',
};
const redirects = { ...moved, ...merged };

// Translated pages whose English page changed since they were translated show a notice.
const stale = staleTranslations();
if (stale.length) console.warn(`[i18n] ${stale.length} translated pages are behind their English page`);

// The sitemap lists each text once. A page not translated yet shows the English text under the
// translation's prefix, and the changelog is English everywhere, so those copies stay out of it,
// with the pages that compare a release against the latest one.
const fallbacks = locales
  .filter((l) => l.code !== 'en')
  .flatMap((l) =>
    docFiles
      .filter((file) => !existsSync(new URL(`./src/content/docs/${l.code}/docs/${file}`, import.meta.url)))
      .map((file) => `/${l.code}/docs/${file.replace(/(index)?\.mdx?$/, '')}`.replace(/\/?$/, '/')),
  );
// When each documentation page and blog post last changed, from git, for the sitemap's lastmod.
// The site job checks out the whole history; without git the sitemap simply has no dates.
const changed = new Map();
try {
  let date;
  const log = execFileSync('git', ['log', '--format=%cI', '--name-only', '--', 'src/content'], {
    cwd: new URL('.', import.meta.url),
    encoding: 'utf8',
  });
  for (const line of log.split('\n')) {
    if (/^\d{4}-\d\d-\d\dT/.test(line)) date = line;
    else if (line && !changed.has(line)) changed.set(line, date);
  }
} catch {}
const lastChange = (path) => {
  const doc = path.match(/^\/(?:([a-z-]+)\/)?docs\/(.*?)\/?$/);
  const post = path.match(/^\/blog\/([^/]+)\/$/);
  const dir = doc && `docs/src/content/docs/${doc[1] ? `${doc[1]}/` : ''}docs/`;
  const stems = doc ? [`${dir}${doc[2] || 'index'}`, `${dir}${doc[2]}/index`] : post ? [`docs/src/content/blog/${post[1]}`] : [];
  for (const stem of stems) {
    const date = changed.get(`${stem}.md`) ?? changed.get(`${stem}.mdx`);
    if (date) return date;
  }
};

const inSitemap = (page) => {
  const path = new URL(page).pathname;
  return !path.includes('...latest') && !/^\/[^/]+\/docs\/changelog\//.test(path) && !fallbacks.includes(path);
};

export default defineConfig({
  site: 'https://volant.sh',
  // The overview used to live here; old links land on the home page.
  // Old addresses keep working after pages were merged or moved.
  redirects,
  vite: {
    define: {
      __VOLANT_VERSION__: JSON.stringify(version),
      __VOLANT_STALE__: JSON.stringify(stale),
      __VOLANT_ANCHORS__: JSON.stringify(anchorMap()),
    },
  },
  integrations: [
    // Mermaid has to come before Starlight so its code fences are claimed first. The colors come
    // from the site's own tokens in custom.css, so one render serves both light and dark.
    mermaid({
      theme: 'base',
      autoTheme: false,
      mermaidConfig: {
        fontFamily: '"Geist Variable", ui-sans-serif, system-ui, sans-serif',
        themeVariables: { fontFamily: '"Geist Variable", ui-sans-serif, system-ui, sans-serif', fontSize: '14px' },
        flowchart: { curve: 'basis', padding: 14, nodeSpacing: 40, rankSpacing: 52 },
        sequence: { mirrorActors: false, actorMargin: 48, boxMargin: 8, noteMargin: 12, messageMargin: 32, width: 140 },
      },
    }),
    // Starlight adds a sitemap of its own unless one is here; this one has the same languages.
    sitemap({
      i18n: {
        defaultLocale: 'root',
        locales: Object.fromEntries(locales.map((l) => [l.code === 'en' ? 'root' : l.code, l.lang])),
      },
      filter: inSitemap,
      serialize: (item) => {
        const date = lastChange(new URL(item.url).pathname);
        return date ? { ...item, lastmod: date } : item;
      },
    }),
    starlight({
      title: 'Volant',
      // English is the source and lives at the root; every translation under its own prefix. A page
      // not translated yet shows the English text with a notice.
      defaultLocale: 'root',
      locales: Object.fromEntries(
        locales.map((l) => [l.code === 'en' ? 'root' : l.code, { label: l.label, lang: l.lang }]),
      ),
      description: 'Run your Ansible playbooks with a fast engine written in Rust.',
      logo: { src: './assets/volant-mark.svg' },
      favicon: '/favicon.svg',
      // The picture a link to any page shows when it is shared.
      head: [
        { tag: 'meta', attrs: { property: 'og:image', content: 'https://volant.sh/og.png' } },
        { tag: 'meta', attrs: { property: 'og:image:width', content: '1200' } },
        { tag: 'meta', attrs: { property: 'og:image:height', content: '630' } },
        { tag: 'meta', attrs: { property: 'og:image:alt', content: shareAlt } },
        { tag: 'meta', attrs: { name: 'twitter:image', content: 'https://volant.sh/og.png' } },
      ],
      // Untranslated pages point search engines at the English page they show.
      routeMiddleware: './src/routeData.ts',
      social: [{ icon: 'github', label: 'GitHub', href: repo }],
      editLink: { baseUrl: `${repo}/edit/main/docs/` },
      lastUpdated: true,
      customCss: ['./src/styles/custom.css'],
      // Expressive Code computes with these colors at build time, so they are real values per
      // theme rather than the site's CSS variables.
      expressiveCode: {
        themes: ['vitesse-dark', 'vitesse-light'],
        styleOverrides: {
          borderRadius: '0.75rem',
          borderColor: ({ theme }) => (theme.type === 'dark' ? '#22282d' : '#dde3e6'),
          codeBackground: ({ theme }) => (theme.type === 'dark' ? '#111417' : '#ffffff'),
          codeFontFamily: "'Geist Mono Variable', ui-monospace, monospace",
          codeFontSize: '0.85rem',
          uiFontFamily: "'Geist Variable', system-ui, sans-serif",
          frames: {
            shadowColor: 'transparent',
            frameBoxShadowCssValue: 'none',
            editorActiveTabBackground: ({ theme }) => (theme.type === 'dark' ? '#111417' : '#ffffff'),
            editorActiveTabIndicatorTopColor: 'transparent',
            editorTabBarBackground: ({ theme }) => (theme.type === 'dark' ? '#171b1f' : '#f5f7f8'),
            editorTabBarBorderBottomColor: ({ theme }) => (theme.type === 'dark' ? '#22282d' : '#dde3e6'),
            terminalBackground: ({ theme }) => (theme.type === 'dark' ? '#111417' : '#ffffff'),
            terminalTitlebarBackground: ({ theme }) => (theme.type === 'dark' ? '#171b1f' : '#f5f7f8'),
            terminalTitlebarBorderBottomColor: ({ theme }) => (theme.type === 'dark' ? '#22282d' : '#dde3e6'),
          },
        },
      },
      components: {
        Head: './src/components/Head.astro',
        EditLink: './src/components/EditLink.astro',
        Header: './src/components/Header.astro',
        PageTitle: './src/components/PageTitle.astro',
        Sidebar: './src/components/Sidebar.astro',
      },
      plugins: [
        // Fails the build on a broken internal link or anchor.
        // Links to a page not translated yet are fine: Starlight shows the English page there.
        starlightLinksValidator({ errorOnFallbackPages: false }),
        // Renders CHANGELOG.md as pages under /changelog/.
        starlightChangelogs(),
        // Publishes /llms.txt and the full text of the site for tools that read documentation.
        starlightLlmsTxt({ projectName: 'Volant' }),
        starlightScrollToTop(),
      ],
      sidebar: translateSidebar([
        {
          label: 'Start here',
          items: [
            { label: 'Why Volant', slug: 'docs' },
            { label: 'Installation', slug: 'docs/start/installation' },
            { label: 'Volant on Windows', slug: 'docs/start/windows' },
            { label: 'Quickstart', slug: 'docs/start/quickstart' },
            { label: 'Will my playbook run?', slug: 'docs/start/compatibility' },
            { label: 'Switch without risk', slug: 'docs/start/switch-without-risk' },
            { label: 'Ansible command names', slug: 'docs/start/ansible-command-names' },
            { label: 'When a run fails', slug: 'docs/start/troubleshooting' },
            { label: 'Questions', slug: 'docs/start/faq' },
          ],
        },
        {
          label: 'Compare',
          items: [
            { label: 'Volant vs ansible-playbook', slug: 'docs/compare/ansible-playbook' },
            { label: 'Volant vs Mitogen', slug: 'docs/compare/mitogen' },
            { label: 'Ansible vs Salt, Puppet, Chef', slug: 'docs/compare/configuration-management' },
          ],
        },
        {
          label: 'Playbooks',
          items: [
            { label: 'Running plays', slug: 'docs/playbooks/how-a-play-runs' },
            { label: 'Roles, includes and imports', slug: 'docs/playbooks/roles' },
            { label: 'Blocks and handlers', slug: 'docs/playbooks/blocks' },
            { label: 'Loops and retries', slug: 'docs/playbooks/loops' },
            { label: 'Delegation, meta and environment', slug: 'docs/playbooks/delegation' },
            { label: 'Check mode, diff and listings', slug: 'docs/playbooks/check-and-diff' },
          ],
        },
        {
          label: 'Variables',
          items: [
            { label: 'Precedence and facts', slug: 'docs/variables/precedence' },
            { label: 'Templating', slug: 'docs/variables/templating' },
            { label: 'Vault', slug: 'docs/variables/vault' },
          ],
        },
        {
          label: 'Hosts',
          items: [
            { label: 'Inventories and the fact cache', slug: 'docs/hosts/inventories' },
            { label: 'Connections and become', slug: 'docs/hosts/connections' },
            { label: 'Cross-host batching', slug: 'docs/hosts/batching' },
          ],
        },
        {
          label: 'Reference',
          items: [
            {
              label: 'Command line',
              items: [
                { label: 'volant playbook', slug: 'docs/reference/cli' },
                { label: 'volant adhoc', slug: 'docs/reference/cli/adhoc' },
                { label: 'volant check', slug: 'docs/reference/cli/check' },
                { label: 'volant compat', slug: 'docs/reference/cli/compat' },
                { label: 'volant config', slug: 'docs/reference/cli/config' },
                { label: 'volant console', slug: 'docs/reference/cli/console' },
                { label: 'volant doc', slug: 'docs/reference/cli/doc' },
                { label: 'volant galaxy', slug: 'docs/reference/cli/galaxy' },
                { label: 'volant pull', slug: 'docs/reference/cli/pull' },
                { label: 'volant inventory', slug: 'docs/reference/cli/inventory' },
                { label: 'volant lock', slug: 'docs/reference/cli/lock' },
                { label: 'volant runtime', slug: 'docs/reference/cli/runtime' },
                { label: 'volant shadow', slug: 'docs/reference/cli/shadow' },
                { label: 'volant shims', slug: 'docs/reference/cli/shims' },
                { label: 'volant vault', slug: 'docs/reference/cli/vault' },
              ],
            },
            { label: 'Configuration', slug: 'docs/reference/configuration' },
            { label: 'Exit codes', slug: 'docs/reference/exit-codes' },
            { label: 'Keywords', slug: 'docs/reference/keywords' },
            { label: 'Modules', slug: 'docs/reference/modules' },
            { label: 'Full support matrix', slug: 'docs/reference/parity' },
            { label: 'Template language', slug: 'docs/reference/templates' },
            { label: 'Managed runtime', slug: 'docs/reference/runtime' },
            { label: 'Run recordings', slug: 'docs/reference/recording' },
            { label: 'Glossary', slug: 'docs/reference/glossary' },
          ],
        },
        {
          label: 'Under the hood',
          items: [
            { label: 'Architecture', slug: 'docs/internals/architecture' },
            { label: 'The agent on your hosts', slug: 'docs/internals/agent' },
            { label: 'The pre-flight check', slug: 'docs/internals/preflight' },
            { label: 'Action plugins', slug: 'docs/internals/action-plugins' },
            { label: 'The warm Python path', slug: 'docs/internals/python' },
            { label: 'Decision records', items: [{ autogenerate: { directory: 'docs/decisions' } }] },
          ],
        },
        {
          label: 'Project',
          items: [
            { label: 'Roadmap', slug: 'docs/project/roadmap' },
            { label: 'Performance', slug: 'docs/project/performance' },
            { label: 'Tests', slug: 'docs/project/tests' },
            { label: 'Maintenance', slug: 'docs/project/maintenance' },
            { label: 'Contributing', link: `${repo}/blob/main/CONTRIBUTING.md`, attrs: { target: '_blank' } },
            { label: 'Changelog', link: '/docs/changelog/' },
            { label: 'Security policy', link: `${repo}/blob/main/SECURITY.md`, attrs: { target: '_blank' } },
          ],
        },
      ]),
    }),
  ],
});
