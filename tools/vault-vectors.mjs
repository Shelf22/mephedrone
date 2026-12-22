// Test vectors for native/src/vault.rs, from the browser's own crypto. Run: node tools/vault-vectors.mjs
const e = new TextEncoder();
const bits = async (secret, salt, iterations) => Buffer.from(await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt: e.encode(salt), iterations },
    await crypto.subtle.importKey("raw", e.encode(secret), "PBKDF2", false, ["deriveBits"]), 256));
console.log((await bits("correct horse battery", "mephedrone-e2e-v2:123456789012345678", 250_000)).toString("base64url"));
console.log((await bits("1234", "00112233445566778899aabbccddeeff", 200_000)).toString("hex"));
