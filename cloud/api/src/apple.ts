// Sign in with Apple (docs/design/cloud-sync.md §4.4; App Store Review 4.8): the iPhone and iPad
// app sends Apple's identity token and authorization code; we check the token against Apple's keys,
// our client ids and the nonce, find or make the account, and hand back a session as for Google.
// The code is traded for a refresh token, kept encrypted, so that deleting the account can revoke
// the app's authorization at Apple, as the guidelines ask. Without the .p8 key (APPLE_P8) signing
// in still works and the trade and the revocation are skipped (logged).

import { SignJWT, createRemoteJWKSet, importPKCS8, jwtVerify, type JWTVerifyGetKey } from "jose";
import type { AppleSignIn } from "../../shared/api";
import type { Env } from "./env";
import { ApiError, fail, sha256hex } from "./http";

const ISSUER = "https://appleid.apple.com";
let keys: JWTVerifyGetKey = createRemoteJWKSet(new URL(`${ISSUER}/auth/keys`));
let send: typeof fetch = (input, init) => fetch(input, init);
/** For the tests: Apple's keys and Apple's endpoints stood in for. */
export function standIn(k: JWTVerifyGetKey | null, f: typeof fetch | null) {
  keys = k ?? createRemoteJWKSet(new URL(`${ISSUER}/auth/keys`));
  send = f ?? ((input, init) => fetch(input, init));
}

/** Apple's relay for "Hide My Email": an address of its own per app, never joined to another account. */
export const RELAY = /@privaterelay\.appleid\.com$/i;

export interface AppleIdentity { subject: string; email: string; verified: boolean; client: string }

/** Checks the identity token: Apple's signature, issuer, one of our client ids, and the nonce (the token carries its SHA-256 in hex). */
export async function verify(env: Env, b: AppleSignIn): Promise<AppleIdentity> {
  if (typeof b.identity_token !== "string" || typeof b.nonce !== "string" || !b.nonce) fail("bad_request", "identity_token and nonce");
  const audience = (env.APPLE_CLIENT_IDS ?? "").split(",").map((s) => s.trim()).filter(Boolean);
  if (!audience.length) fail("unavailable", "Sign in with Apple isn't set up");
  try {
    const { payload: p } = await jwtVerify(b.identity_token, keys, { issuer: ISSUER, audience });
    if (typeof p.sub !== "string" || !p.sub) fail("unauthorized", "the Apple sign-in has no subject");
    if (p.nonce !== (await sha256hex(b.nonce))) fail("unauthorized", "the Apple sign-in doesn't match this request");
    // Apple sends booleans as strings in some tokens.
    const verified = p.email_verified === true || p.email_verified === "true";
    const email = typeof p.email === "string" ? p.email.trim() : "";
    return { subject: p.sub!, email, verified, client: typeof p.aud === "string" ? p.aud : audience.find((a) => (p.aud as string[]).includes(a))! };
  } catch (e) {
    if (e instanceof ApiError) throw e;
    return fail("unauthorized", "the Apple sign-in couldn't be verified");
  }
}

/** The .p8 as PEM, however it was stored: as the file, with "\\n" for line ends, in hex (what `security find-generic-password -w`
 *  prints for a value with line ends), or as the bare base64 body. */
export function pem(p8: string): string {
  let s = p8.trim();
  if (/^([0-9a-f]{2})+$/i.test(s)) s = new TextDecoder().decode(Uint8Array.from(s.match(/../g)!, (h) => parseInt(h, 16))).trim();
  s = s.replace(/\\n/g, "\n");
  return s.includes("-----BEGIN") ? s : `-----BEGIN PRIVATE KEY-----\n${s}\n-----END PRIVATE KEY-----`;
}

/** The client secret Apple's token and revoke endpoints want: an ES256 JWT signed with the .p8 key, five minutes long. */
async function clientSecret(env: Env, client: string): Promise<string | null> {
  if (!env.APPLE_P8 || !env.APPLE_KEY_ID || !env.APPLE_TEAM_ID) return null;
  const key = await importPKCS8(pem(env.APPLE_P8), "ES256");
  const t = Math.floor(Date.now() / 1000);
  return new SignJWT({}).setProtectedHeader({ alg: "ES256", kid: env.APPLE_KEY_ID }).setIssuer(env.APPLE_TEAM_ID).setIssuedAt(t).setExpirationTime(t + 300).setAudience(ISSUER).setSubject(client).sign(key);
}

/** The refresh token's key: derived from the .p8 key (a new .p8 leaves the old ones unreadable, and their revocation is skipped). */
async function sealKey(env: Env): Promise<CryptoKey> {
  const base = await crypto.subtle.importKey("raw", new TextEncoder().encode(pem(env.APPLE_P8!)), "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey({ name: "HKDF", hash: "SHA-256", salt: new TextEncoder().encode("quiet apple refresh token"), info: new Uint8Array() }, base, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
}
const b64 = (u: Uint8Array) => btoa(String.fromCharCode(...u));
const unb64 = (s: string) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

export async function seal(env: Env, text: string): Promise<string> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await sealKey(env), new TextEncoder().encode(text)));
  return `v1.${b64(iv)}.${b64(ct)}`;
}
export async function unseal(env: Env, sealed: string): Promise<string | null> {
  const [v, iv, ct] = sealed.split(".");
  if (v !== "v1" || !iv || !ct) return null;
  try { return new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv: unb64(iv) }, await sealKey(env), unb64(ct))); } catch { return null; }
}

/** Trades the authorization code for a refresh token and keeps it, sealed. Never fails the sign-in. */
export async function keep(env: Env, user: string, id: AppleIdentity, code: unknown): Promise<void> {
  if (typeof code !== "string" || !code) return;
  try {
    const secret = await clientSecret(env, id.client);
    if (!secret) { console.log("apple: no .p8 key, the authorization code isn't traded (revoking on deletion will be skipped)"); return; }
    const r = await send(`${ISSUER}/auth/token`, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" }, body: new URLSearchParams({ client_id: id.client, client_secret: secret, code, grant_type: "authorization_code" }) });
    const j = (await r.json().catch(() => ({}))) as { refresh_token?: string; error?: string };
    if (!r.ok || !j.refresh_token) { console.log(`apple: trading the code failed: ${r.status} ${j.error ?? ""}`); return; }
    await env.DB.prepare("INSERT INTO apple_tokens (subject, user_id, client_id, refresh_sealed, created_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(subject) DO UPDATE SET user_id = excluded.user_id, client_id = excluded.client_id, refresh_sealed = excluded.refresh_sealed, created_at = excluded.created_at")
      .bind(id.subject, user, id.client, await seal(env, j.refresh_token), Date.now()).run();
  } catch (e) {
    console.log(`apple: trading the code failed: ${e instanceof Error ? e.message : e}`);
  }
}

/** Deleting an account, or taking its Apple sign-in away: revokes each of its Apple authorizations at Apple, then forgets the tokens. Never fails. */
export async function revoke(env: Env, user: string): Promise<void> {
  const rows = (await env.DB.prepare("SELECT subject, client_id, refresh_sealed FROM apple_tokens WHERE user_id = ?").bind(user).all<{ subject: string; client_id: string; refresh_sealed: string }>()).results;
  for (const row of rows) {
    try {
      const secret = await clientSecret(env, row.client_id);
      const token = secret ? await unseal(env, row.refresh_sealed) : null;
      if (!secret || !token) { console.log(`apple: revoking skipped for an account being deleted (${secret ? "token unreadable" : "no .p8 key"})`); continue; }
      const r = await send(`${ISSUER}/auth/revoke`, { method: "POST", headers: { "Content-Type": "application/x-www-form-urlencoded" }, body: new URLSearchParams({ client_id: row.client_id, client_secret: secret, token, token_type_hint: "refresh_token" }) });
      if (!r.ok) console.log(`apple: revoking failed: ${r.status}`);
    } catch (e) {
      console.log(`apple: revoking failed: ${e instanceof Error ? e.message : e}`);
    }
  }
  await env.DB.prepare("DELETE FROM apple_tokens WHERE user_id = ?").bind(user).run();
}
