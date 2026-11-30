// The second mirror of FERRO, on Cloudflare: one address that answers even when
// Heroku sleeps. Every request goes to Heroku first; when it does not answer (or
// answers with an error of its own), the installation script and the binaries
// (/install.sh, /dl/...) come from GitHub Pages, and the pages of the site are
// redirected there. Binaries fetched once are kept at the edge: they are served
// from there when neither answers. Each binary is checked by its SHA-256 (and
// `ferro self update` checks its signature) wherever it comes from.

const HEROKU = "https://ferro-c71e6a3f34d3.herokuapp.com";
const PAGES = "https://maxlestage.github.io/FERRO";
const WAIT = 8000;

async function from(origin, path, request) {
  const response = await fetch(origin + path, {
    method: request.method,
    headers: { "user-agent": request.headers.get("user-agent") || "ferro-mirror" },
    redirect: "follow",
    signal: AbortSignal.timeout(WAIT),
  });
  if (response.status >= 500) throw new Error(`${origin} answered ${response.status}`);
  return response;
}

function marked(response, origin) {
  const headers = new Headers(response.headers);
  headers.set("x-ferro-origin", origin);
  return new Response(response.body, { status: response.status, headers });
}

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    const path = url.pathname + url.search;
    const file = url.pathname === "/install.sh" || url.pathname.startsWith("/dl/");
    if (request.method !== "GET" && request.method !== "HEAD") {
      return new Response("Method not allowed", { status: 405 });
    }
    const cache = caches.default;
    const key = new Request(url.origin + url.pathname);
    try {
      const response = await from(HEROKU, path, request);
      if (file && response.ok && request.method === "GET") {
        ctx.waitUntil(cache.put(key, response.clone()));
      }
      return marked(response, "heroku");
    } catch (_) {
      if (!file) {
        return Response.redirect(PAGES + path, 302);
      }
      try {
        const response = await from(PAGES, path, request);
        if (response.ok && request.method === "GET") {
          ctx.waitUntil(cache.put(key, response.clone()));
        }
        return marked(response, "github-pages");
      } catch (_) {
        const kept = await cache.match(key);
        if (kept) return marked(kept, "edge-cache");
        return new Response("FERRO: no copy answers right now, try again later.\n", { status: 503 });
      }
    }
  },
};
