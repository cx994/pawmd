// Sign in with Apple (api/src/apple.ts): Apple's keys and endpoints stood in for by local ones.
import { SignJWT, createLocalJWKSet, exportJWK, exportPKCS8, generateKeyPair } from "jose";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import api from "../api/src/index";
import { standIn, unseal } from "../api/src/apple";
import { sha256hex } from "../api/src/http";
import { E, call } from "./helpers";
import { SELF } from "cloudflare:test";
import { internalApi } from "../api/src/ops";
import web, { type Env as WebEnv } from "../web/src/index";

const CLIENT = "com.s1dashu.quietmd";
let signer: CryptoKey, p8: string;
const sent: { url: string; body: URLSearchParams }[] = [];

beforeAll(async () => {
  const pair = await generateKeyPair("ES256", { extractable: true });
  signer = pair.privateKey as CryptoKey;
  const jwk = { ...(await exportJWK(pair.publicKey)), kid: "apple-test", alg: "ES256" };
  // The .p8 for the client secret: another key of the same kind.
  p8 = await exportPKCS8((await generateKeyPair("ES256", { extractable: true })).privateKey);
  standIn(createLocalJWKSet({ keys: [jwk] }), async (input, init) => {
    const url = String(input);
    sent.push({ url, body: new URLSearchParams(String(init?.body ?? "")) });
    if (url.endsWith("/auth/token")) return Response.json({ access_token: "a", refresh_token: `r-${sent.length}`, id_token: "x" });
    return new Response(null, { status: 200 });
  });
});
afterEach(() => { sent.length = 0; });

async function token(claims: Record<string, unknown>, nonce: string, over: { aud?: string; iss?: string } = {}) {
  return new SignJWT({ nonce: await sha256hex(nonce), ...claims }).setProtectedHeader({ alg: "ES256", kid: "apple-test" })
    .setIssuer(over.iss ?? "https://appleid.apple.com").setAudience(over.aud ?? CLIENT).setIssuedAt().setExpirationTime("5m").sign(signer);
}

const ctx = () => ({ waitUntil() {}, passThroughOnException() {}, props: {} }) as unknown as ExecutionContext;
const withKey = (over: Record<string, unknown> = {}) => ({ ...E, APPLE_P8: p8, APPLE_KEY_ID: "KEY123", APPLE_TEAM_ID: "TEAM123", ...over });
const apple = (env: any, b: Record<string, unknown>) => api.fetch(new Request("https://api.test/v1/auth/apple", { method: "POST", headers: { "Quiet-Protocol": "1", "Content-Type": "application/json" }, body: JSON.stringify({ platform: "ios", device_id: "iphone-1", device_name: "iPhone", ...b }) }), env, ctx());

describe("Sign in with Apple", () => {
  it("makes an account, trades the code for a refresh token and keeps it sealed", async () => {
    const env = withKey();
    const r = await apple(env, { identity_token: await token({ sub: "apple-1", email: "one@example.com", email_verified: "true" }, "n1"), nonce: "n1", authorization_code: "code-1", name: "One Person" });
    expect(r.status).toBe(200);
    const j = (await r.json()) as any;
    expect(j.token).toMatch(/^qs_/);
    expect(j.user).toMatchObject({ email: "one@example.com", name: "One Person" });
    expect((await call(j.token, "GET", "/v1/me")).status).toBe(200);
    const trade = sent.find((s) => s.url.endsWith("/auth/token"))!;
    expect(trade.body.get("code")).toBe("code-1");
    expect(trade.body.get("client_id")).toBe(CLIENT);
    expect(trade.body.get("client_secret")!.split(".")).toHaveLength(3);
    const row = await E.DB.prepare("SELECT refresh_sealed FROM apple_tokens WHERE subject = 'apple-1'").first();
    expect(row.refresh_sealed).not.toContain("r-");
    expect(await unseal(env, row.refresh_sealed)).toMatch(/^r-/);
    const id = await E.DB.prepare("SELECT provider FROM identities WHERE subject = 'apple-1'").first();
    expect(id.provider).toBe("apple");
  });

  it("turns away a wrong nonce, another app's token, another issuer, and a token not from Apple's keys", async () => {
    const env = withKey();
    const bad = [
      { identity_token: await token({ sub: "apple-2" }, "right"), nonce: "wrong" },
      { identity_token: await token({ sub: "apple-2" }, "n", { aud: "com.other.app" }), nonce: "n" },
      { identity_token: await token({ sub: "apple-2" }, "n", { iss: "https://evil.example" }), nonce: "n" },
      { identity_token: await new SignJWT({ sub: "apple-2", nonce: await sha256hex("n") }).setProtectedHeader({ alg: "ES256", kid: "apple-test" }).setIssuer("https://appleid.apple.com").setAudience(CLIENT).setExpirationTime("5m").sign((await generateKeyPair("ES256")).privateKey), nonce: "n" },
      { identity_token: await token({ sub: "apple-2" }, "n") }, // no nonce sent
    ];
    for (const b of bad) expect((await apple(env, b)).status, JSON.stringify(b).slice(0, 60)).toBeGreaterThanOrEqual(400);
    expect(await E.DB.prepare("SELECT 1 FROM identities WHERE subject = 'apple-2'").first()).toBeNull();
  });

  it("joins a verified email to the Google account that has it, but never a relay address", async () => {
    const env = withKey();
    const g = await call(null, "POST", "/v1/auth/google", { id_token: "dev:both@example.com", device_id: "mac", device_name: "Mac", platform: "macos" });
    const gUser = ((await g.json()) as any).user.id;
    const a = (await (await apple(env, { identity_token: await token({ sub: "apple-3", email: "Both@example.com", email_verified: true }, "n"), nonce: "n" })).json()) as any;
    expect(a.user.id).toBe(gUser);
    const unverified = (await (await apple(env, { identity_token: await token({ sub: "apple-4", email: "both@example.com", email_verified: false }, "n"), nonce: "n" })).json()) as any;
    expect(unverified.user.id).not.toBe(gUser);
    const relay = (await (await apple(env, { identity_token: await token({ sub: "apple-5", email: "abc@privaterelay.appleid.com", email_verified: true, is_private_email: true }, "n"), nonce: "n" })).json()) as any;
    expect(relay.user.id).not.toBe(gUser);
    expect(relay.user.email).toBe("abc@privaterelay.appleid.com");
  });

  it("signs in again to the same account (Apple sends the email only the first time)", async () => {
    const env = withKey();
    const first = (await (await apple(env, { identity_token: await token({ sub: "apple-6", email: "six@example.com", email_verified: true }, "n"), nonce: "n" })).json()) as any;
    const again = (await (await apple(env, { identity_token: await token({ sub: "apple-6" }, "m"), nonce: "m" })).json()) as any;
    expect(again.user.id).toBe(first.user.id);
    expect(again.user.email).toBe("six@example.com");
  });

  it("revokes at Apple when the account is deleted, and skips it without the .p8 key", async () => {
    const env = withKey();
    const j = (await (await apple(env, { identity_token: await token({ sub: "apple-7", email: "seven@example.com", email_verified: true }, "n"), nonce: "n", authorization_code: "c7" })).json()) as any;
    sent.length = 0;
    const del = await api.fetch(new Request("https://api.test/v1/me", { method: "DELETE", headers: { "Quiet-Protocol": "1", Authorization: `Bearer ${j.token}`, "Content-Type": "application/json" }, body: JSON.stringify({ confirm: "seven@example.com" }) }), env, ctx());
    expect(del.status).toBe(202);
    const revoke = sent.find((s) => s.url.endsWith("/auth/revoke"))!;
    expect(revoke.body.get("token")).toMatch(/^r-/);
    expect(revoke.body.get("token_type_hint")).toBe("refresh_token");
    expect(await E.DB.prepare("SELECT 1 FROM apple_tokens WHERE subject = 'apple-7'").first()).toBeNull();

    // No .p8: signing in works, nothing is traded, deleting goes through.
    const bare = { ...E };
    sent.length = 0;
    const k = (await (await apple(bare, { identity_token: await token({ sub: "apple-8", email: "eight@example.com", email_verified: true }, "n"), nonce: "n", authorization_code: "c8" })).json()) as any;
    expect(k.token).toMatch(/^qs_/);
    expect(sent).toHaveLength(0);
    const del2 = await api.fetch(new Request("https://api.test/v1/me", { method: "DELETE", headers: { "Quiet-Protocol": "1", Authorization: `Bearer ${k.token}`, "Content-Type": "application/json" }, body: JSON.stringify({ confirm: "eight@example.com" }) }), bare, ctx());
    expect(del2.status).toBe(202);
  });

  it("reads the .p8 however it was stored: the file, hex from the keychain, or the bare body", async () => {
    const hex = Buffer.from(p8).toString("hex"), bare = p8.replace(/-----[A-Z ]+-----/g, "").replace(/\s+/g, "");
    for (const [i, key] of [hex, bare, p8.replace(/\n/g, "\\n")].entries()) {
      sent.length = 0;
      const r = await apple(withKey({ APPLE_P8: key }), { identity_token: await token({ sub: `apple-p8-${i}`, email: `p8-${i}@example.com`, email_verified: true }, "n"), nonce: "n", authorization_code: "c" });
      expect(r.status).toBe(200);
      expect(sent.find((s) => s.url.endsWith("/auth/token"))?.body.get("client_secret")?.split(".")).toHaveLength(3);
    }
  });

  it("keeps the closed beta: a new Apple account needs an allowlist entry", async () => {
    const env = withKey({ SIGNUP: undefined });
    const r = await apple(env, { identity_token: await token({ sub: "apple-9", email: "x@privaterelay.appleid.com", email_verified: true }, "n"), nonce: "n" });
    expect(r.status).toBe(403);
    expect(JSON.stringify(await r.json())).toContain("closed_beta");
  });
});

describe("Ways to sign in (POST/DELETE /v1/me/sign-ins)", () => {
  const req = (env: any, token: string, method: string, path: string, b?: unknown) => api.fetch(new Request(`https://api.test${path}`, { method, headers: { "Quiet-Protocol": "1", Authorization: `Bearer ${token}`, "Content-Type": "application/json" }, body: b === undefined ? undefined : JSON.stringify(b) }), env, ctx());
  const google = async (env: any, email: string) => ((await (await api.fetch(new Request("https://api.test/v1/auth/google", { method: "POST", headers: { "Quiet-Protocol": "1", "Content-Type": "application/json" }, body: JSON.stringify({ id_token: `dev:${email}`, device_id: `d-${email}`, device_name: "Mac", platform: "macos" }) }), env, ctx())).json()) as any).token as string;
  const viaApple = async (sub: string, email: string, code?: string) => ({ provider: "apple", identity_token: await token({ sub, email, email_verified: true }, "n"), nonce: "n", ...(code ? { authorization_code: code } : {}) });
  const ways = async (env: any, t: string) => ((await (await req(env, t, "GET", "/v1/me")).json()) as any).sign_ins.map((s: any) => s.provider);

  it("adds Apple to a Google account, signs in with either to the same account, and takes one away but never the last", async () => {
    const env = withKey();
    const t = await google(env, "link-1@example.com");
    expect(await ways(env, t)).toEqual(["google"]);
    const r = await req(env, t, "POST", "/v1/me/sign-ins", await viaApple("apple-link-1", "relay-1@privaterelay.appleid.com", "code-l1"));
    expect(r.status).toBe(200);
    expect(((await r.json()) as any).sign_ins).toEqual([{ provider: "google", email: "link-1@example.com" }, { provider: "apple", email: "relay-1@privaterelay.appleid.com" }]);
    expect(sent.some((s) => s.body.get("code") === "code-l1")).toBe(true);
    // Signing in with Apple now lands in the Google account.
    const a = (await (await apple(env, { identity_token: await token({ sub: "apple-link-1", email: "relay-1@privaterelay.appleid.com" }, "n"), nonce: "n" })).json()) as any;
    const me = async (tok: string) => ((await (await req(env, tok, "GET", "/v1/me")).json()) as any).user.id;
    expect(await me(a.token)).toBe(await me(t));
    // Adding it again changes nothing.
    expect((await req(env, t, "POST", "/v1/me/sign-ins", await viaApple("apple-link-1", "relay-1@privaterelay.appleid.com"))).status).toBe(200);
    expect(await ways(env, t)).toEqual(["google", "apple"]);
    // Another Apple ID while one is there: remove that first.
    expect((await req(env, t, "POST", "/v1/me/sign-ins", await viaApple("apple-link-other", "o@example.com"))).status).toBe(403);
    // Taking Apple away revokes it at Apple; Google, the last, stays.
    sent.length = 0;
    const d = await req(env, t, "DELETE", "/v1/me/sign-ins/apple");
    expect(d.status).toBe(200);
    expect(sent.some((s) => s.url.endsWith("/auth/revoke"))).toBe(true);
    expect(await ways(env, t)).toEqual(["google"]);
    expect((await req(env, t, "DELETE", "/v1/me/sign-ins/google")).status).toBe(403);
    expect(await ways(env, t)).toEqual(["google"]);
    expect((await req(env, t, "DELETE", "/v1/me/sign-ins/github")).status).toBe(400);
  });

  it("takes over an empty account the other way made, and refuses one that has folders", async () => {
    const env = withKey();
    // Signed in with Apple first by mistake: an empty account.
    const empty = (await (await apple(env, { identity_token: await token({ sub: "apple-link-2", email: "two@privaterelay.appleid.com", email_verified: true }, "n"), nonce: "n" })).json()) as any;
    const t = await google(env, "link-2@example.com");
    const r = await req(env, t, "POST", "/v1/me/sign-ins", await viaApple("apple-link-2", "two@privaterelay.appleid.com"));
    expect(r.status).toBe(200);
    expect(await ways(env, t)).toEqual(["google", "apple"]);
    expect((await req(env, empty.token, "GET", "/v1/me")).status).toBe(401);
    const audit = await E.DB.prepare("SELECT detail FROM audit WHERE kind = 'link' ORDER BY time DESC LIMIT 1").first();
    expect(audit.detail).toContain("empty account");

    // An Apple account with a folder in it stays where it is.
    const full = (await (await apple(env, { identity_token: await token({ sub: "apple-link-3", email: "three@privaterelay.appleid.com", email_verified: true }, "n"), nonce: "n" })).json()) as any;
    expect((await req(env, full.token, "POST", "/v1/libraries", { name: "Notes", format: 1 })).status).toBeLessThan(300);
    const g = await google(env, "link-3@example.com");
    const refused = await req(env, g, "POST", "/v1/me/sign-ins", await viaApple("apple-link-3", "three@privaterelay.appleid.com"));
    expect(refused.status).toBe(403);
    expect(await ways(env, g)).toEqual(["google"]);
    expect((await req(env, full.token, "GET", "/v1/me")).status).toBe(200);
  });

  it("keeps this account's own sign-in when the empty one had both", async () => {
    const env = withKey();
    // The empty account signs in with Apple and a second Google account; this one has its own Google.
    const empty = (await (await apple(env, { identity_token: await token({ sub: "apple-link-4", email: "four@privaterelay.appleid.com", email_verified: true }, "n"), nonce: "n" })).json()) as any;
    expect((await req(env, empty.token, "POST", "/v1/me/sign-ins", { provider: "google", id_token: "dev:spare-4@example.com" })).status).toBe(200);
    const t = await google(env, "link-4@example.com");
    expect((await req(env, t, "POST", "/v1/me/sign-ins", await viaApple("apple-link-4", "four@privaterelay.appleid.com"))).status).toBe(200);
    const all = ((await (await req(env, t, "GET", "/v1/me")).json()) as any).sign_ins;
    expect(all).toEqual([{ provider: "google", email: "link-4@example.com" }, { provider: "apple", email: "four@privaterelay.appleid.com" }]);
  });
});

describe("Sign in with Apple on the web (app.quiet.md /auth/apple)", () => {
  const SITE = "https://app.test", WEB = "com.s1dashu.quietmd.web";
  const webEnv = (over: Partial<WebEnv> = {}) => ({ ENVIRONMENT: "dev", API: "", DB: E.DB, INTERNAL: internalApi(withKey()), GOOGLE_WEB_CLIENT_ID: "", APPLE_SERVICES_ID: WEB, API_WORKER: { fetch: (r: Request) => SELF.fetch(r) }, ASSETS: { fetch: async () => new Response("", { status: 404 }) }, ...over }) as unknown as WebEnv;
  const get = (path: string, cookie = "", env = webEnv()) => web.fetch(new Request(`${SITE}${path}`, { headers: cookie ? { Cookie: cookie } : {}, redirect: "manual" }), env);
  /** Apple's form_post: from its own site, with none of this site's cookies. */
  const fromApple = (form: Record<string, string>, env = webEnv()) => web.fetch(new Request(`${SITE}/auth/apple/callback`, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded", Origin: "https://appleid.apple.com" }, body: new URLSearchParams(form), redirect: "manual" }), env);
  const cookies = (r: Response) => r.headers.getSetCookie().map((c) => c.split(";")[0]).filter((c) => !c.endsWith("="));
  /** Starts at /auth/apple?…, answers as Apple would with a token for `sub`, and follows to /auth/apple/finish with `extra` cookies. */
  async function through(query: string, sub: string, email: string, extra = "", over: { user?: string; error?: string; tamper?: boolean } = {}) {
    const start = await get(`/auth/apple?${query}`, extra);
    expect(start.status).toBe(302);
    const to = new URL(start.headers.get("Location")!);
    expect(to.origin + to.pathname).toBe("https://appleid.apple.com/auth/authorize");
    expect(to.searchParams.get("client_id")).toBe(WEB);
    expect(to.searchParams.get("response_mode")).toBe("form_post");
    expect(to.searchParams.get("redirect_uri")).toBe(`${SITE}/auth/apple/callback`);
    const stateCookie = cookies(start)[0];
    expect(start.headers.get("Set-Cookie")).toContain("SameSite=Lax");
    const [, clear] = stateCookie.split("=")[1].split(".");
    // The token carries the nonce Apple was given (the hash of the clear one, or the desktop's hash).
    const t = await new SignJWT({ nonce: to.searchParams.get("nonce"), sub, email, email_verified: true }).setProtectedHeader({ alg: "ES256", kid: "apple-test" })
      .setIssuer("https://appleid.apple.com").setAudience(WEB).setIssuedAt().setExpirationTime("5m").sign(signer);
    const cb = await fromApple(over.error ? { state: to.searchParams.get("state")!, error: over.error } : { state: over.tamper ? "forged" : to.searchParams.get("state")!, code: "web-code", id_token: t, ...(over.user ? { user: over.user } : {}) });
    expect(cb.status).toBe(303);
    expect(cb.headers.get("Location")).toBe("/auth/apple/finish");
    const answer = cookies(cb)[0] ?? "";
    const done = await get("/auth/apple/finish", [stateCookie, answer, extra].filter(Boolean).join("; "));
    expect(done.status).toBe(303);
    return { done, clear, nonceHash: to.searchParams.get("nonce")! };
  }

  it("signs in here, with the name Apple sends the first time, and refuses a forged or cancelled answer", async () => {
    const { done, clear, nonceHash } = await through("next=%2F%3Fsettings%3Dsync", "apple-web-1", "web1@privaterelay.appleid.com", "", { user: JSON.stringify({ name: { firstName: "Web", lastName: "One" } }) });
    expect(nonceHash).toBe(await sha256hex(clear));
    expect(done.headers.get("Location")).toBe("/?settings=sync");
    const session = cookies(done).find((c) => c.startsWith("__Host-quiet_session="))!;
    expect(session).toMatch(/=qs_/);
    const me = (await (await call(session.split("=")[1], "GET", "/v1/me")).json()) as any;
    expect(me.user).toMatchObject({ email: "web1@privaterelay.appleid.com", name: "Web One" });
    expect(sent.find((s) => s.url.endsWith("/auth/token"))?.body.get("client_id")).toBe(WEB);
    expect((await through("", "apple-web-1", "web1@privaterelay.appleid.com", "", { tamper: true })).done.headers.get("Location")).toBe("/?error=state");
    expect((await through("", "apple-web-1", "web1@privaterelay.appleid.com", "", { error: "user_cancelled_authorize" })).done.headers.get("Location")).toBe("/?error=cancelled");
    // An answer with no sign-in started in this browser.
    const lone = await get("/auth/apple/finish");
    expect(lone.headers.get("Location")).toBe("/?error=state");
  });

  it("adds Apple to the account signed in here and goes back to Settings › Sync", async () => {
    const env = webEnv();
    const g = await web.fetch(new Request(`${SITE}/auth/test`, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded", Origin: SITE }, body: new URLSearchParams({ id_token: "dev:web-link@example.com" }), redirect: "manual" }), env);
    const session = g.headers.get("Set-Cookie")!.split(";")[0];
    const { done } = await through("link=1", "apple-web-2", "w2@privaterelay.appleid.com", session);
    expect(done.headers.get("Location")).toBe("/?settings=sync&linked=apple");
    const me = (await (await call(session.split("=")[1], "GET", "/v1/me")).json()) as any;
    expect(me.sign_ins.map((s: any) => s.provider)).toEqual(["google", "apple"]);
    // Signed out meanwhile: nothing added.
    expect((await through("link=1", "apple-web-3", "w3@privaterelay.appleid.com")).done.headers.get("Location")).toBe("/?settings=sync&link_error=signed_out");
  });

  it("hands the desktop's sign-in to its port with the desktop's own state and nonce", async () => {
    const hash = await sha256hex("the-desktop-nonce");
    const { done } = await through(`desktop=51234&state=desktop-state-0123456789&nonce_hash=${hash}`, "apple-web-4", "w4@privaterelay.appleid.com");
    const to = new URL(done.headers.get("Location")!);
    expect(to.origin + to.pathname).toBe("http://127.0.0.1:51234/apple");
    expect(to.searchParams.get("state")).toBe("desktop-state-0123456789");
    expect(to.searchParams.get("code")).toBe("web-code");
    expect(to.searchParams.get("id_token")!.split(".")).toHaveLength(3);
    // The app hands it to the service with its clear nonce.
    const r = await apple(withKey(), { identity_token: to.searchParams.get("id_token"), nonce: "the-desktop-nonce", authorization_code: "web-code", platform: "macos" });
    expect(r.status).toBe(200);
    // A port or state that isn't one, and Apple not set up here.
    expect((await get(`/auth/apple?desktop=x&state=s&nonce_hash=${hash}`)).status).toBe(200);
    expect((await get("/auth/apple", "", webEnv({ APPLE_SERVICES_ID: undefined }))).headers.get("Location")).toBe("/?error=not_configured");
  });
});
