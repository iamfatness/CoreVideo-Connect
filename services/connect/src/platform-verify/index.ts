// VENDORED, do not edit: verbatim copy of cvp-platform-core services/platform/src/verify/index.ts at
// commit f09ab9ab367fa75b12cd2dd3c8dab03dfc4dc97e (last change to that directory on main). Update
// by copying the directory again and changing this header; never rewrite the checks here.

// Reference verifiers for platform access tokens, leases and DPoP proofs
// (docs/reference/platform-api.md C1-C4). This directory imports nothing outside itself: phases 2
// and 3 copy it as the code form of the contract.

export { verifyAccessToken, ACCESS_LIFETIME_S, ACCESS_SKEW_S, MACHINE_PRODUCTS, PERSON_PRODUCTS, type AccessClaims } from "./accessToken";
export { DpopError, verifyDpop, normaliseHtu, DPOP_MAX_SKEW_S, type DpopErrorReason } from "./dpop";
export { b64urlDecode, b64urlEncode, isThumbprint, jwkThumbprint, sha256b64url, type P256PublicJwk } from "./jwk";
export { TokenError, type Jwks, type TokenErrorReason } from "./jws";
export { verifyLease, LEASE, LEASE_TIERS, type LeaseClaims } from "./lease";
