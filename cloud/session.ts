/** The session is one encrypted cookie, so the server does not have to store who signed in. */
import { base64url, EncryptJWT, jwtDecrypt } from 'jose'
import type { Env } from './env.ts'
import type { Installation } from './github-app.ts'

export interface Session {
  userId: number
  login: string
  /** The GitHub token of the person. It never leaves this cookie unencrypted. */
  token: string
  installations: Installation[]
}

/** GitHub ends the token of a person after 8 hours, so the session ends with it. */
export const SESSION_SECONDS = 8 * 3600
export const SESSION_COOKIE = '__Host-session'
export const LOGIN_COOKIE = '__Host-login'
export const LOGIN_SECONDS = 600

const key = (env: Env) => {
  const bytes = base64url.decode(env.SESSION_SECRET)
  if (bytes.length !== 32) throw new Error('SESSION_SECRET must have 32 bytes')
  return bytes
}

/** `use` keeps the two kinds of cookies apart, so one can never pass as the other. */
export const seal = (env: Env, use: 'session' | 'login', data: object, seconds: number): Promise<string> =>
  new EncryptJWT({ data }).setProtectedHeader({ alg: 'dir', enc: 'A256GCM' }).setAudience(use).setIssuedAt().setExpirationTime(`${seconds}s`).encrypt(key(env))

/** Returns null when the cookie is missing, old, or changed by someone. */
export async function open<T>(env: Env, use: 'session' | 'login', value: string | undefined): Promise<T | null> {
  if (!value) return null
  try {
    const { payload } = await jwtDecrypt(value, key(env), { audience: use, keyManagementAlgorithms: ['dir'], contentEncryptionAlgorithms: ['A256GCM'] })
    return payload.data as T
  } catch {
    return null
  }
}
