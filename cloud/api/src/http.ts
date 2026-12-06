import { P, type ErrorBody, type ErrorCode } from "../../shared/api";

/** A failure with one of the shared error codes; the router turns it into `{error}`. */
export class ApiError extends Error {
  constructor(public code: ErrorCode, message: string, public extra: Partial<ErrorBody["error"]> = {}) { super(message); }
  get status(): number { return P.errors[this.code]; }
}

export const fail = (code: ErrorCode, message: string, extra: Partial<ErrorBody["error"]> = {}): never => { throw new ApiError(code, message, extra); };

export function json(v: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(v), { status, headers: { "Content-Type": "application/json", ...headers } });
}

export function errorResponse(e: ApiError): Response {
  const body: ErrorBody = { error: { code: e.code, message: e.message, ...e.extra } };
  const headers: Record<string, string> = e.extra.retry_after ? { "Retry-After": String(e.extra.retry_after) } : {};
  return json(body, e.status, headers);
}

export async function body<T>(req: Request): Promise<T> {
  try { return await req.json() as T; } catch { return fail("bad_request", "the body isn't JSON"); }
}

export const now = () => Date.now();

export async function sha256hex(s: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** A random id: `prefix` and 26 base32 characters (128 bits). */
export function newId(prefix: string): string {
  const b = crypto.getRandomValues(new Uint8Array(16));
  const a = "abcdefghijklmnopqrstuvwxyz234567";
  let bits = 0, v = 0, out = "";
  for (const x of b) { v = (v << 8) | x; bits += 8; while (bits >= 5) { out += a[(v >>> (bits - 5)) & 31]; bits -= 5; } }
  if (bits) out += a[(v << (5 - bits)) & 31];
  return prefix + out;
}
