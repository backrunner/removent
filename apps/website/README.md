# Removent website

The public Removent site, built with **svedocs 0.2.4**, Svelte 5, and SvelteKit. It includes a custom landing page and documentation theme, English and Simplified Chinese content, local search, and system/light/dark appearance. It includes localized support forms and a server-only OnFire intake Worker.

## Develop

Use Node 24+ and pnpm 12.3.4 (declared in `package.json`). From this directory:

```sh
pnpm install
pnpm dev
```

## Validate and preview

```sh
pnpm check
pnpm check:docs
pnpm test:support
pnpm build
pnpm exec playwright install chromium webkit
pnpm test
pnpm preview
```

The browser tests run against the production build. They cover protocol preview controls, localized navigation and search, theme persistence, 320–768px layouts, grouped documentation navigation, mobile page contents, document anchors and code copy, metadata and markdown endpoints, download fallbacks, and unknown routes. Screenshots and failure traces are written to ignored `test-results/`.

## Deploy to Cloudflare

The production site is **https://removent.pwp.sh**. `pnpm build` writes the complete site to `build/`; Wrangler deploys it as Cloudflare Workers Static Assets using `wrangler.jsonc`. Cloudflare manages the custom domain and HTTPS certificate. Unknown paths serve `404.html` with a 404 status. Pages remain prerendered. Only `POST /api/support` runs Worker code. The product-specific `ONFIRE_API_KEY` is a Cloudflare Secret; product/type IDs and the rate-limit binding are declared in `wrangler.jsonc`. No customer token is returned to the browser.

With Wrangler authenticated to the Alkinum account, deploy from this directory:

```sh
pnpm install --frozen-lockfile
pnpm run deploy
```

The deploy command checks types and documentation, builds the site, and runs `wrangler deploy`. To inspect the deployment configuration without publishing, run `pnpm build` followed by `pnpm exec wrangler deploy --dry-run`.

The main GitHub Actions CI builds the site, validates both languages, runs Chromium and WebKit tests, and uploads the static output as the `Removent-website` artifact. The release workflow requires this CI to pass for the exact release commit. Website deployment uses the Wrangler command above and does not run automatically on an app release.

The default canonical origin is `https://removent.pwp.sh`. Override it only when building for a different publishing target, and update the Wrangler custom domain to match:

```sh
SITE_URL=https://your-domain.example pnpm build
```

Use the same origin when generating and serving the site. The English and Chinese standalone pages include downloads, privacy, support and licenses. Documentation lives at `/docs` and `/docs/zh`. The prerendered HTML includes the locale, and `/ios-notices.txt` serves the same acknowledgements as the iPhone and iPad build. The site also includes Open Graph images, a sitemap, robots.txt, Markdown twins, and the `llms.txt` interface. The search index loads in the browser on demand.

The main download button resolves the latest stable DMG through GitHub's release API, with a Releases-page fallback when lookup fails. Release announcements in the homepage, docs sidebar, and download pages use separate, explicit release-notes links. Keep all three surfaces and both languages in sync when publishing a release. Publish the referenced release before deploying its announcement; prereleases must not replace the stable button or automatic-update feed.

## Theme and content

- `svedocs.config.ts`: site settings, origin, search, locales, metadata, and theme tokens.
- `vite.config.ts`: registered Navbar, DocsShell, and Footer replacements.
- `src/lib/theme.css`: slate, blue, and teal theme tokens, typography, responsive geometry, and reading surfaces.
- `src/lib/theme/DocsShell.svelte` and `DocsNavigation.svelte`: grouped guide navigation, overview shortcuts, reading panel, mobile contents, and source links.
- `src/lib/Landing.svelte`: asymmetric product hero, protocol preview, real app screenshots, and relay diagram.
- `src/lib/ReleaseDownload.svelte`: stable-release download card with a bounded GitHub lookup and fallback.
- `src/lib/ConnectionPreview.svelte`: keyboard-accessible protocol illustration; it does not open real sessions.
- `src/lib/messages.ts` and `shell-messages.ts`: localized interface copy.
- `content/docs/{en,zh}`: 11 guides per language, adapted from the current repository documentation.
- `content/pages/{en,zh}`: homepage metadata, download information, and privacy information.

Mirror relative Markdown paths between languages. Keep compiled content, page discovery, route resolution, search loading, metadata, and locale mapping owned by svedocs. `pnpm check:docs` validates links, assets, and complete translation coverage.

Brand assets come from `../assets/branding/`. Product screenshots come from `../docs/images/settings-native-{light,dark}.png`. The connection preview contains illustrative hostnames and no fabricated latency or connection measurements. Feature claims distinguish native RVP, VNC, and RDP; update the public guides when those implementations change.

## Support intake operations

Email to `removent@support.alkinum.com` goes through a Cloudflare Email Routing rule matching that exact recipient and targeting the main `onfire` Worker. The Removent product has Cloudflare inbound enabled. Outbound mail uses Cloudflare Email Sending with the same sender and Reply-To address. The rule, product settings and sender-domain verification are managed separately from the website Worker.

The form submits an email, subject, message, category, language and optional app/OS/device details. OnFire validates Turnstile server-side. The Worker enforces the canonical origin, bounded JSON, input limits and five attempts per IP per minute. An uncertain ticket POST is never retried automatically.

The public Turnstile site key belongs to the existing OnFire widget. Its hostname list includes `removent.pwp.sh`; its matching verification secret remains in OnFire. Keep hostname registration aligned when changing deployment domains.

The local release record includes the website product credential’s expiration date. Before expiry, rotate it with the same product scope, replace the Worker Secret, and verify a test ticket. Keep private credentials and contact details in Git-ignored `../../userdata/release/` with mode 0600.

Run `pnpm test:support` for server tests. Browser tests exercise a mocked Turnstile callback and support API. The current release's website, mail and published URL checks are recorded in `../../dist/app-store-ios/0.2.0-1/readiness.json`.
