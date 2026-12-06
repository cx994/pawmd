// The pages' frame: one stylesheet in the app's design system (docs/design/DESIGN_SYSTEM.md,
// src/design/mod.rs): shadcn Nova's neutral colours, Vega's sizes, R = 12 and its steps, cards
// edged the affectUI way (a 0.5px ring and a soft drop, `shadow::frame`), on the app's window grey
// as the note sits on the sidebar. Light and dark, phone width up. No scripts at all: forms post,
// the server redirects.

export const h = (s: unknown) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

const CSS = `
:root {
  color-scheme: light dark;
  /* design::color (Nova, Neutral); --page is craft::WINDOW, the sidebar's grey */
  --page: #eff0f1; --card: #ffffff; --fg: #0a0a0a; --muted-fg: #737373;
  --primary: #171717; --primary-fg: #fafafa; --muted: #f5f5f5; --secondary: #f5f5f5;
  --border: #e5e5e5; --input: #e5e5e5; --field: #ffffff; --ring: #a1a1a1;
  --destructive: #e7000b; --destructive-soft: rgba(231, 0, 11, .1); --destructive-hover: rgba(231, 0, 11, .2);
  /* chip yellow / green: Tailwind 200 under 800 */
  --warn-bg: #fef08a; --warn-fg: #854d0e; --ok-bg: #bbf7d0; --ok-fg: #166534;
  /* design::shadow::{frame, xs} */
  --frame: 0 0 0 .5px rgba(0, 0, 0, .1), 0 1px 1px -1px rgba(0, 0, 0, .1), 0 1px 2px rgba(0, 0, 0, .05);
  --xs: 0 1px 2px rgba(0, 0, 0, .05);
  --font: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Hiragino Sans GB", "Segoe UI", "Microsoft YaHei", Inter, Helvetica, Arial, sans-serif;
  --r: 12px; /* design::R; md R-2, xl R+4 */
}
@media (prefers-color-scheme: dark) {
  :root {
    --page: #1c1c1c; --card: #262626; --fg: #fafafa; --muted-fg: #a1a1a1;
    --primary: #e5e5e5; --primary-fg: #171717; --muted: #262626; --secondary: #404040;
    --border: rgba(255, 255, 255, .1); --input: rgba(255, 255, 255, .15); --field: rgba(255, 255, 255, .045); --ring: #737373;
    --destructive: #ff6467; --destructive-soft: rgba(255, 100, 103, .2); --destructive-hover: rgba(255, 100, 103, .3);
    --warn-bg: rgba(66, 32, 6, .6); --warn-fg: #facc15; --ok-bg: rgba(5, 46, 22, .6); --ok-fg: #4ade80;
    --frame: 0 0 0 .5px rgba(255, 255, 255, .12), 0 1px 2px rgba(0, 0, 0, .4);
    --xs: none;
  }
}
* { box-sizing: border-box; }
html, body { margin: 0; }
body { font: 14px/20px var(--font); color: var(--fg); background: var(--page); -webkit-font-smoothing: antialiased; min-height: 100svh; display: flex; flex-direction: column; }
a { color: var(--fg); text-decoration: underline; text-underline-offset: 4px; text-decoration-color: var(--ring); }
a:hover { text-decoration-color: var(--fg); }
nav { display: flex; align-items: center; justify-content: space-between; gap: 12px; height: 56px; padding: 0 max(16px, 3vw); }
.brand { display: flex; align-items: center; gap: 8px; color: var(--fg); text-decoration: none; font-weight: 600; font-size: 15px; }
.brand img { width: 24px; height: 24px; border-radius: 6px; }
nav .links { display: flex; gap: 4px; align-items: center; }
nav .btn { border-color: transparent; background: transparent; box-shadow: none; }
nav .btn:hover { background: rgba(0, 0, 0, .045); }
main { width: min(672px, 100%); margin: 0 auto; padding: 8px 16px 48px; flex: 1; }
main.narrow { width: min(448px, 100%); }
h1 { font-size: 24px; line-height: 32px; letter-spacing: -.02em; font-weight: 600; margin: 32px 0 4px; }
h2 { font-size: 16px; line-height: 24px; font-weight: 600; margin: 0 0 2px; }
p { margin: 8px 0; }
.lede { color: var(--muted-fg); font-size: 14px; }
.muted { color: var(--muted-fg); font-size: 13px; line-height: 18px; }
.card { background: var(--card); border-radius: calc(var(--r) + 4px); box-shadow: var(--frame); padding: 24px; margin: 16px 0; }
.card > :first-child { margin-top: 0; }
.row { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
.row.between { justify-content: space-between; }
.grow { flex: 1; min-width: 0; }
.btn {
  display: inline-flex; align-items: center; justify-content: center; gap: 8px; height: 36px; padding: 0 12px; border-radius: calc(var(--r) - 2px);
  font: 500 14px/1 var(--font); text-decoration: none; cursor: pointer; white-space: nowrap;
  color: var(--fg); background: var(--field); border: 1px solid var(--input); box-shadow: var(--xs);
}
.btn:hover { background: var(--muted); }
.btn.primary { background: var(--primary); color: var(--primary-fg); border-color: transparent; box-shadow: none; }
.btn.primary:hover { background: color-mix(in srgb, var(--primary) 90%, transparent); }
.btn.danger { color: var(--destructive); background: var(--destructive-soft); border-color: transparent; box-shadow: none; }
.btn.danger:hover { background: var(--destructive-hover); }
.btn.danger.solid { background: var(--destructive); color: #fff; }
.btn.danger.solid:hover { background: color-mix(in srgb, var(--destructive) 90%, transparent); }
.btn.big { height: 40px; padding: 0 16px; width: 100%; }
.btn.apple { background: #000; color: #fff; border-color: transparent; box-shadow: none; }
.btn.apple:hover { background: #222; }
.btn.lg { height: 40px; padding: 0 20px; }
.center .actions { margin-top: 24px; }
.btn[disabled], .btn.disabled { opacity: .5; pointer-events: none; }
.btn svg { width: 16px; height: 16px; }
@media (prefers-color-scheme: dark) { .btn:hover { background: var(--input); } nav .btn:hover { background: rgba(255, 255, 255, .06); } }
form { margin: 0; }
form.inline { display: inline; }
input[type=text], input[type=email] {
  height: 36px; padding: 0 10px; border-radius: calc(var(--r) - 2px); border: 1px solid var(--input); background: var(--field); color: var(--fg);
  box-shadow: var(--xs); font: 14px var(--font); width: 100%; outline: none;
}
input[type=text]:focus, input[type=email]:focus { border-color: var(--ring); box-shadow: 0 0 0 3px color-mix(in srgb, var(--ring) 50%, transparent); }
input[type=checkbox] { width: 16px; height: 16px; margin: 0; accent-color: var(--primary); }
label.check { display: inline-flex; gap: 8px; align-items: center; font-size: 14px; }
.avatar { width: 40px; height: 40px; border-radius: 50%; background: var(--secondary); color: var(--fg); display: grid; place-items: center; font-weight: 500; font-size: 16px; overflow: hidden; flex: none; }
.avatar img { width: 100%; height: 100%; object-fit: cover; }
.bar { display: flex; height: 8px; border-radius: 99px; overflow: hidden; background: var(--muted); margin: 16px 0 8px; }
@media (prefers-color-scheme: dark) { .bar { background: var(--input); } }
.bar i { display: block; height: 100%; }
.cur { background: var(--primary); }
.his { background: var(--ring); }
.legend { display: flex; flex-wrap: wrap; gap: 4px 16px; font-size: 13px; color: var(--muted-fg); }
.legend b { display: inline-block; width: 8px; height: 8px; border-radius: 2px; margin-right: 6px; }
ul.list { list-style: none; padding: 0; margin: 8px 0 0; }
ul.list li { display: flex; align-items: center; gap: 12px; padding: 12px 0; border-top: 1px solid var(--border); flex-wrap: wrap; }
ul.list li:first-child { border-top: 0; }
.name { font-weight: 500; overflow-wrap: anywhere; }
.note { border-radius: calc(var(--r) - 2px); padding: 10px 14px; margin: 16px 0; font-size: 14px; background: var(--card); box-shadow: var(--frame); }
.note.ok { color: var(--fg); }
.note.warn { color: var(--fg); }
.note.err { color: var(--destructive); }
.danger-zone h2 { color: var(--destructive); }
.center { text-align: center; }
.big-icon { width: 40px; height: 40px; margin: 12vh auto 0; color: var(--muted-fg); }
.big-icon.err { color: var(--destructive); }
.prose h2 { margin: 28px 0 6px; }
.prose ul { padding-left: 20px; }
.prose li { margin: 4px 0; }
.prose p, .prose li { color: color-mix(in srgb, var(--fg) 85%, transparent); }
.badge { display: inline-flex; align-items: center; height: 20px; padding: 0 8px; border-radius: 99px; font-size: 12px; font-weight: 500; background: var(--secondary); color: var(--fg); vertical-align: 1px; }
.badge.ok { background: var(--ok-bg); color: var(--ok-fg); }
.badge.warn { background: var(--warn-bg); color: var(--warn-fg); }
footer { display: flex; justify-content: center; flex-wrap: wrap; gap: 6px 18px; padding: 24px 16px 32px; font-size: 13px; color: var(--muted-fg); }
footer a { color: var(--muted-fg); text-decoration: none; }
footer a:hover { color: var(--fg); }
@media (max-width: 520px) { .card { padding: 16px; } ul.list li .btn { height: 32px; } }
`;

export interface PageOpts { title: string; signedIn?: boolean; narrow?: boolean; refresh?: number; status?: number; noindex?: boolean }

export const ICON = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">`;
/** Apple's logo for Sign in with Apple (Apple's guidelines ask for it on the button); path after Simple Icons (CC0). A trademark of Apple Inc. */
export const APPLE = `<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"/></svg>`;
export const GOOGLE = `<svg viewBox="0 0 48 48" aria-hidden="true"><path fill="#FFC107" d="M43.6 20.5H42V20H24v8h11.3C33.7 32.7 29.2 36 24 36c-6.6 0-12-5.4-12-12s5.4-12 12-12c3.1 0 5.8 1.2 7.9 3.1l5.7-5.7C34 6.1 29.3 4 24 4 12.9 4 4 12.9 4 24s8.9 20 20 20 20-8.9 20-20c0-1.3-.1-2.4-.4-3.5z"/><path fill="#FF3D00" d="m6.3 14.7 6.6 4.8C14.7 15.1 19 12 24 12c3.1 0 5.8 1.2 7.9 3.1l5.7-5.7C34 6.1 29.3 4 24 4 16.3 4 9.7 8.3 6.3 14.7z"/><path fill="#4CAF50" d="M24 44c5.2 0 9.9-2 13.4-5.2l-6.2-5.2C29.2 35.1 26.7 36 24 36c-5.2 0-9.6-3.3-11.3-8l-6.5 5C9.5 39.6 16.2 44 24 44z"/><path fill="#1976D2" d="M43.6 20.5H42V20H24v8h11.3c-.8 2.2-2.2 4.2-4.1 5.6l6.2 5.2C37 39.2 44 34 44 24c0-1.3-.1-2.4-.4-3.5z"/></svg>`;

export function page(o: PageOpts, body: string, headers: Record<string, string> = {}): Response {
  const nav = o.signedIn
    ? `<div class="links"><a class="btn" href="/">Open Quiet</a><a class="btn" href="/?settings=sync">Account</a><form class="inline" method="post" action="/auth/sign-out"><button class="btn">Sign out</button></form></div>`
    : `<div class="links"><a class="btn" href="https://quiet.md">quiet.md</a></div>`;
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">` +
    `<title>${h(o.title)}</title><meta name="color-scheme" content="light dark"><link rel="icon" href="https://quiet.md/icon.png">` +
    (o.refresh ? `<meta http-equiv="refresh" content="${o.refresh}">` : "") + (o.noindex ? `<meta name="robots" content="noindex">` : "") +
    `<style>${CSS}</style></head><body>` +
    `<nav><a class="brand" href="/"><img src="https://quiet.md/icon.png" alt="">Quiet</a>${nav}</nav>` +
    `<main${o.narrow ? ` class="narrow"` : ""}>${body}</main>` +
    `<footer><a href="/privacy">Privacy</a><a href="/terms">Terms</a><a href="/status">Status</a><a href="https://quiet.md">quiet.md</a></footer></body></html>`;
  return new Response(html, { status: o.status ?? 200, headers: { "Content-Type": "text/html; charset=utf-8", ...SECURITY, ...headers } });
}

/**
 * The web client's page (/) and files: its own scripts and wasm (instantiated: 'wasm-unsafe-eval'),
 * its sync worker, requests and the live feed to this origin only. No inline script. A file
 * opened in a tab is shown in a frame of its blob (src/web.rs, show_file), titled by its name.
 */
export const APP_SECURITY: Record<string, string> = {
  "Content-Security-Policy": "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self' https://*.googleusercontent.com; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://quiet.md https://*.googleusercontent.com; font-src 'self' data:; frame-src blob:; object-src 'none'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
  "X-Frame-Options": "DENY",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "strict-origin-when-cross-origin",
  "Permissions-Policy": "camera=(), microphone=(), geolocation=()",
  "Strict-Transport-Security": "max-age=31536000",
};

export const SECURITY: Record<string, string> = {
  "Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'; img-src https://quiet.md https://*.googleusercontent.com data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
  "X-Frame-Options": "DENY",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "strict-origin-when-cross-origin",
  "Permissions-Policy": "camera=(), microphone=(), geolocation=()",
  "Strict-Transport-Security": "max-age=31536000",
};

export function bytes(n: number): string {
  // Binary multiples, so the 2 GiB quota reads "2 GB" as the product says.
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let v = n, i = -1;
  do { v /= 1024; i++; } while (v >= 1024 && i < u.length - 1);
  return `${v >= 100 ? Math.round(v) : v.toFixed(1).replace(/\.0$/, "")} ${u[i]}`;
}

export function ago(ms: number, t = Date.now()): string {
  const s = Math.max(0, Math.round((t - ms) / 1000));
  if (s < 60) return "just now";
  const m = Math.round(s / 60); if (m < 60) return `${m} minute${m === 1 ? "" : "s"} ago`;
  const hr = Math.round(m / 60); if (hr < 24) return `${hr} hour${hr === 1 ? "" : "s"} ago`;
  const d = Math.round(hr / 24); if (d < 60) return `${d} day${d === 1 ? "" : "s"} ago`;
  return date(ms);
}

export const date = (ms: number) => new Date(ms).toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
export const time = (ms: number) => `${date(ms)}, ${new Date(ms).toISOString().slice(11, 16)} UTC`;
