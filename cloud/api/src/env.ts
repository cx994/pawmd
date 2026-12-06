import type { Account } from "./account";
import type { Library } from "./library";
import type { Limiter } from "./limiter";

export interface Env {
  DB: D1Database;
  /** Blobs (file contents and chunks), keyed `u/<user id>/o/<sha>`; exports under `exports/<user id>/`. */
  OBJECTS: R2Bucket;
  LIBRARY: DurableObjectNamespace<Library>;
  ACCOUNT: DurableObjectNamespace<Account>;
  /** Sign-in attempts per address (limiter.ts). */
  LIMITER: DurableObjectNamespace<Limiter>;
  /** `dev` | `staging` | `prod`. */
  ENVIRONMENT: string;
  /** Google OAuth client ids accepted as `aud`, comma-separated (desktop, web). */
  GOOGLE_CLIENT_IDS: string;
  /** Sign in with Apple's client ids accepted as `aud`, comma-separated: the app's bundle id, later a Services ID. Unset: `/v1/auth/apple` is unavailable. */
  APPLE_CLIENT_IDS?: string;
  /** Secrets for trading Apple's authorization code and revoking on deletion (apple.ts): the .p8 key's PEM, its key id, the team id. Without them signing in works and both are skipped. */
  APPLE_P8?: string;
  APPLE_KEY_ID?: string;
  APPLE_TEAM_ID?: string;
  /** `1` only in dev: `id_token` `dev:<email>` signs in without Google. Never set in staging or prod. */
  DEV_AUTH?: string;
  /**
   * Staging only (a wrangler secret): `id_token` `test:<secret>:<email>`
   * signs in without Google, for the automated end-to-end tests. Ignored in prod.
   */
  TEST_AUTH_SECRET?: string;
  /** This Worker's public origin, for links it hands out (an export's download link). */
  PUBLIC_API: string;
  /** app.quiet.md's origin: its `/v1/*` requests, passed on unchanged, carry the web client's session cookie (§12). */
  PUBLIC_WEB?: string;
  /** `open`: anyone with a Google account may make one (dev). Otherwise only the allowlist's (the closed beta, staging and prod). */
  SIGNUP?: string;
  /** Apps older than this are asked to update. */
  MIN_APP?: string;
}
