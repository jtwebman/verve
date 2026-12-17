# vervelang.org

Static site for Verve. Serve this folder's `public/` directory as-is. No build, third-party requests or database required. Fonts and their licenses live under `public/fonts/`.

## Preview

From the repository root run `python3 -m http.server 4189 --bind 127.0.0.1 --directory vervelang.org/public` and open http://127.0.0.1:4189. Use HTTP so the JavaScript modules load.

## Update the roadmap

Edit `public/roadmap.js`. The order of the entries is the order visitors see. Use `planned`, `active` or `complete` for each state. Mark at most one milestone active. The banner and default open milestone follow the active milestone or the last completed one.

Update the summary and completion test from the project plan. When an experiment finishes, summarize its measured result and link to a published report via `evidence`. Verify public links before deploying. M1 figures come from `../m1/RESULTS.md`. The playground illustrates a single boundary condition in JavaScript and does not execute a solver.

## Cloudflare

The [Workers static assets configuration](https://developers.cloudflare.com/workers/static-assets/) in `wrangler.jsonc` serves only `public/` on the [custom domain](https://developers.cloudflare.com/workers/configuration/routing/custom-domains/) `vervelang.org`. Run `npx wrangler dev` from this directory for a local preview.

The `account_id` in `wrangler.jsonc` pins deployments to the personal Cloudflare account that owns `vervelang.org`. Run `npx wrangler whoami` and confirm the listed accounts include that ID. If only the work account appears, switch logins and leave the configured ID unchanged.

```sh
npx wrangler deploy
```

Before publishing, check narrow and wide screens, keyboard navigation, reduced motion, dragging and pausing the knot, the three withdrawal presets with the bug on and off, and every roadmap entry.

## Search and sharing

Each page has its own canonical URL, Open Graph and X card metadata, and structured data in its static HTML. The 1200 × 630 preview is `public/verve-card.png`. When adding a page, include its canonical URL in `public/sitemap.xml`. Keep the two AI discovery files identical by editing `public/llms.txt` and copying it to `public/llm.txt`. The crawl rules live in `public/robots.txt`. After deployment, check the public response because Cloudflare can append or prepend its own rules.
