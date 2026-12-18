// A fake OpenID Connect provider for the dashboard's "Continue with Google" test: discovery, a
// JWKS, an authorization endpoint that approves at once as the person set with POST /_as, and a
// token endpoint that checks the client, the redirect URI and the PKCE verifier like Google does.
// It also plays GitHub for "Continue with GitHub" (ADR 0039): /login/oauth/authorize,
// /login/oauth/access_token, /user and /user/emails, as the person set with POST /_as_github.
// Prints its issuer URL on the first line. Throwaway keys, made at start.
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { createServer } from "node:http";

export const CLIENT_ID = "dash-e2e.apps.example";
export const CLIENT_SECRET = "GOCSPX-dash-e2e-not-a-secret";
export const GH_CLIENT_ID = "Ov23li-dash-e2e";
export const GH_CLIENT_SECRET = "gh-dash-e2e-not-a-secret";

const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = { ...publicKey.export({ format: "jwk" }), kid: "k1", alg: "RS256", use: "sig" };
const b64url = (b) => Buffer.from(b).toString("base64url");
let person = { sub: "nobody", email: "nobody@example.com" };
const grants = new Map();
let ghPerson = { id: 1, email: "nobody@example.com" };
const ghGrants = new Map();
const ghTokens = new Map();

const server = createServer(async (req, res) => {
  const url = new URL(req.url, issuer);
  const body = await new Promise((r) => {
    let d = "";
    req.on("data", (c) => (d += c));
    req.on("end", () => r(d));
  });
  const send = (status, obj) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(obj));
  };
  if (url.pathname === "/.well-known/openid-configuration") {
    return send(200, {
      issuer,
      authorization_endpoint: `${issuer}/authorize`,
      token_endpoint: `${issuer}/token`,
      jwks_uri: `${issuer}/jwks`,
      code_challenge_methods_supported: ["S256"],
    });
  }
  if (url.pathname === "/jwks") return send(200, { keys: [jwk] });
  // ---- GitHub ----
  if (url.pathname === "/_as_github" && req.method === "POST") {
    ghPerson = JSON.parse(body);
    return send(200, { ok: true });
  }
  if (url.pathname === "/login/oauth/authorize") {
    const q = url.searchParams;
    if (q.get("client_id") !== GH_CLIENT_ID || q.get("scope") !== "user:email" || q.get("code_challenge_method") !== "S256")
      return send(400, { error: "invalid_request" });
    const code = b64url(randomBytes(12));
    ghGrants.set(code, { person: ghPerson, challenge: q.get("code_challenge"), redirect: q.get("redirect_uri") });
    const back = new URL(q.get("redirect_uri"));
    back.searchParams.set("code", code);
    back.searchParams.set("state", q.get("state"));
    res.writeHead(302, { location: back.toString() });
    return res.end();
  }
  if (url.pathname === "/login/oauth/access_token" && req.method === "POST") {
    const f = new URLSearchParams(body);
    if (f.get("client_id") !== GH_CLIENT_ID || f.get("client_secret") !== GH_CLIENT_SECRET) return send(200, { error: "incorrect_client_credentials" });
    const g = ghGrants.get(f.get("code"));
    ghGrants.delete(f.get("code"));
    const challenge = createHash("sha256").update(f.get("code_verifier") ?? "").digest("base64url");
    if (!g || challenge !== g.challenge || f.get("redirect_uri") !== g.redirect) return send(200, { error: "bad_verification_code" });
    const token = `gho_${b64url(randomBytes(12))}`;
    ghTokens.set(token, g.person);
    return send(200, { access_token: token, token_type: "bearer", scope: "user:email" });
  }
  if (url.pathname === "/user" || url.pathname === "/user/emails") {
    const p = ghTokens.get((req.headers.authorization ?? "").replace(/^Bearer /, ""));
    if (!p) return send(401, { message: "Bad credentials" });
    if (url.pathname === "/user") return send(200, { id: p.id, login: `user${p.id}` });
    return send(200, [{ email: p.email, primary: true, verified: true, visibility: null }]);
  }
  if (url.pathname === "/_as" && req.method === "POST") {
    person = JSON.parse(body);
    return send(200, { ok: true });
  }
  if (url.pathname === "/authorize") {
    const q = url.searchParams;
    if (q.get("client_id") !== CLIENT_ID || q.get("code_challenge_method") !== "S256") return send(400, { error: "invalid_request" });
    const code = b64url(randomBytes(12));
    grants.set(code, { person, nonce: q.get("nonce"), challenge: q.get("code_challenge"), redirect: q.get("redirect_uri") });
    const back = new URL(q.get("redirect_uri"));
    back.searchParams.set("code", code);
    back.searchParams.set("state", q.get("state"));
    res.writeHead(302, { location: back.toString() });
    return res.end();
  }
  if (url.pathname === "/token" && req.method === "POST") {
    const f = new URLSearchParams(body);
    if (f.get("client_id") !== CLIENT_ID || f.get("client_secret") !== CLIENT_SECRET) return send(401, { error: "invalid_client" });
    const g = grants.get(f.get("code"));
    grants.delete(f.get("code"));
    if (!g) return send(400, { error: "invalid_grant" });
    const challenge = createHash("sha256").update(f.get("code_verifier") ?? "").digest("base64url");
    if (challenge !== g.challenge || f.get("redirect_uri") !== g.redirect) return send(400, { error: "invalid_grant" });
    const now = Math.floor(Date.now() / 1000);
    const head = b64url(JSON.stringify({ alg: "RS256", kid: "k1", typ: "JWT" }));
    const claims = b64url(
      JSON.stringify({ iss: issuer, aud: CLIENT_ID, sub: g.person.sub, email: g.person.email, email_verified: true, nonce: g.nonce, iat: now, exp: now + 3600 }),
    );
    const sig = sign("sha256", Buffer.from(`${head}.${claims}`), privateKey).toString("base64url");
    return send(200, { id_token: `${head}.${claims}.${sig}`, access_token: "fake", token_type: "Bearer", expires_in: 3599 });
  }
  send(404, { error: "not_found" });
});

let issuer = "";
server.listen(Number(process.env.FAKE_OIDC_PORT || 0), "127.0.0.1", () => {
  issuer = `http://127.0.0.1:${server.address().port}`;
  console.log(issuer);
});
