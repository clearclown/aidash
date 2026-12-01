/** One Saved Site Sign-in as the server lists it: the domain and when it was saved, never a value. */
export type SavedSignin = { domain: string; saved_at: string };

export function signinsPath(tenant: string): string {
  return `/api/tenants/${encodeURIComponent(tenant)}/site-signins`;
}
export function mySigninsPath(tenant: string): string {
  return `${signinsPath(tenant)}/mine`;
}
export function mySigninPath(tenant: string, domain: string): string {
  return `${mySigninsPath(tenant)}/${encodeURIComponent(domain)}`;
}
export function personSigninsPath(tenant: string, subject: string): string {
  return `${signinsPath(tenant)}?subject=${encodeURIComponent(subject)}`;
}
