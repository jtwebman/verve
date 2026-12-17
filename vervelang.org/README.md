# vervelang.org

Static site for Verve. Serve this folder's `public/` directory as-is. No build, third-party requests or database required. Fonts and their licenses live under `public/fonts/`.

## Preview

From the repository root run `python3 -m http.server 4189 --bind 127.0.0.1 --directory vervelang.org/public` and open http://127.0.0.1:4189. Use HTTP so the JavaScript modules load.

## Update the roadmap

Edit `public/roadmap.js`. The order of the entries is the order visitors see. Use `planned`, `active` or `complete` for each state. Mark at most one milestone active. The banner and default open milestone follow the active milestone or the last completed one.

Update the summary and completion test from the project plan. When an experiment finishes, summarize its measured result and link to a published report via `evidence`. Verify public links before deploying. M1 figures come from `../m1/RESULTS.md`. The playground illustrates a single boundary condition in JavaScript and does not execute a solver.

## Cloudflare

The [Workers static assets configuration](https://developers.cloudflare.com/workers/static-assets/) in `wrangler.jsonc` serves only `public/`. Run `npx wrangler dev` from this directory for a Cloudflare preview. To publish, use this directory as the Workers project root, skip the build and use `npx wrangler deploy` with the intended Cloudflare account. Domain binding is separate. No DNS routes are included.

Before publishing, check narrow and wide screens, keyboard navigation, reduced motion, dragging and pausing the knot, the three withdrawal presets with the bug on and off, and every roadmap entry.
