// Test vectors for native/core and native/phoenix, from the browser's own crypto. Run: node tools/vault-vectors.mjs
const e = new TextEncoder();
const bits = async (secret, salt, iterations) => Buffer.from(await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt: e.encode(salt), iterations },
    await crypto.subtle.importKey("raw", e.encode(secret), "PBKDF2", false, ["deriveBits"]), 256));
console.log((await bits("correct horse battery", "mephedrone-e2e-v2:123456789012345678", 250_000)).toString("base64url"));
console.log((await bits("1234", "00112233445566778899aabbccddeeff", 200_000)).toString("hex"));
// a whole message for native/phoenix/tests, with the ID of the stand-in's first chat
const chat = process.argv[2] ?? "1125899906842624", iv = new Uint8Array(12).fill(9);
const key = await crypto.subtle.importKey("raw", await bits("correct horse battery", "mephedrone-e2e-v2:" + chat, 250_000), "AES-GCM", false, ["encrypt"]);
const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, e.encode("from the desktop app é🐦"));
console.log(`🔒 Encrypted message ([MEPHEDRONE]). Read it: <https://shelf22.github.io/mephedrone/r#c=${chat}&m=${Buffer.concat([iv, Buffer.from(ct)]).toString("base64url")}>`);
