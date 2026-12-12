// RUM contract v3: the loader's redaction, scrub, start and user calls on hand-built events, and the fetch script's refusals.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const source = readFileSync(new URL("../src/rum.js", import.meta.url), "utf8");
const fetch_script = fileURLToPath(new URL("../fetch-rum-sdk.sh", import.meta.url));
let instances = 0;

// A fresh module per call, so started and signed-out state never leaks between tests.
async function load() {
  const code = `${source}\n// instance ${++instances}\n`;
  return import(`data:text/javascript;base64,${Buffer.from(code).toString("base64")}`);
}

const CONFIG = {
  site: "",
  organization: "example-org",
  client_token: "example-token",
  service: "app",
  env: "test",
  version: "1.2.3",
  session_sample_rate: 100,
};

function element(tag, attrs = {}, parent = null) {
  return { nodeType: 1, tagName: tag.toUpperCase(), parentElement: parent, getAttribute: (k) => attrs[k] ?? null };
}

// A page with one host and a stub SDK that records each call.
function page(t, host = "app.example") {
  const scripts = [];
  const calls = [];
  globalThis.location = { host, origin: host ? `https://${host}` : "" };
  globalThis.document = { createElement: () => ({}), head: { appendChild: (el) => scripts.push(el) } };
  globalThis.O2_RUM = {
    init: (options) => calls.push(["init", options]),
    setUser: (user) => calls.push(["setUser", user]),
    clearUser: () => calls.push(["clearUser"]),
    stopSession: () => calls.push(["stopSession"]),
    setTrackingConsent: (value) => calls.push(["consent", value]),
    setGlobalContextProperty: (key, value) => calls.push(["context", key, value]),
    addError: (error, context) => calls.push(["error", error, context]),
  };
  const warn = t.mock.method(console, "warn", () => {});
  return { scripts, calls, warn };
}

test("redaction removes credentials from URLs, headers, JSON and free text", async () => {
  const { rum_redact } = await load();
  const cases = [
    ["GET https://h/api/v1/hot/7?token=abc123&page=2 failed", "GET https://h/api/v1/hot/7?token=[redacted]&page=2 failed"],
    ["/auth/callback?code=xyz&state=s1&next=/vms", "/auth/callback?code=[redacted]&state=[redacted]&next=/vms"],
    ["/#vms/1/shell?session=2&tab=log", "/#vms/1/shell?session=[redacted]&tab=log"],
    ["https://user:pw@h/p?X-Amz-Signature=beef&X-Amz-Credential=AK%2F1&sig=1&se=2026", "https://[redacted]@h/p?X-Amz-Signature=[redacted]&X-Amz-Credential=[redacted]&sig=[redacted]&se=2026"],
    ["Authorization: Bearer abc.DEF-123\nCookie: a=b; sid=c\nSet-Cookie: s=1\nVary: Cookie", "Authorization: [redacted]\nCookie: [redacted]\nSet-Cookie: [redacted]\nVary: Cookie"],
    ['{"error":"vm 42 not found","password":"hunter2","state":"running","client_token":"t","apiKey":"k1","cache_key":"c"}',
      '{"error":"vm 42 not found","password":"[redacted]","state":"running","client_token":"[redacted]","apiKey":"[redacted]","cache_key":"c"}'],
    ["sent Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln and id eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln", "sent Bearer [redacted] and id [redacted]"],
    ["token 0123456789abcdef0123456789abcdef01234567 from vault hvs.0123456789abcdef, ntfy tk_abcdefghijklmnopqrstuvwxyz12",
      "token [redacted] from vault [redacted], ntfy [redacted]"],
    ["password: hunter2 csrf_token=q key=abc", "password: [redacted] csrf_token=[redacted] key=[redacted]"],
    ["store open failed: password=hunter2 for user 42; error: token=abc123", "store open failed: password=[redacted] for user 42; error: token=[redacted]"],
    ["revoked api key lfg_AbCdEfGhIjKlMnOpQrStUvWx0123456789", "revoked api key [redacted]"],
    ['error: password: hunter2; detail: "secret": "x"', 'error: password: [redacted]; detail: "secret": "[redacted]"'],
    ['msg: "token=abc" a=b=secret=c', 'msg: "token=[redacted]" a=b=secret=[redacted]'],
    ["login session=abc session_token=abc sessionid=abc JSESSIONID=abc", "login session=[redacted] session_token=[redacted] sessionid=[redacted] JSESSIONID=[redacted]"],
    ["Cookie: sessionid=abc", "Cookie: [redacted]"],
    ["error: token=abc123", "error: token=[redacted]"],
    ["msg: api_key=xyz", "msg: api_key=[redacted]"],
    ["budget sync refused key fgb_AbCdEfGhIjKlMnOpQr12 for user 42", "budget sync refused key [redacted] for user 42"],
    ["run 7 sync failed at lat=37.77 lon=-122.41 after 3 points", "run 7 sync failed at lat=[redacted] lon=[redacted] after 3 points"],
    ["fix 37.7749,-122.4194 dropped; next 37.774900, -122.419400", "fix [redacted] dropped; next [redacted]"],
    ['{"id":7,"latitude":37.7749,"longitude":-122.4194,"startLng":-122.41,"accuracy":5}',
      '{"id":7,"latitude":[redacted],"longitude":[redacted],"startLng":[redacted],"accuracy":5}'],
    ['{"type":"LineString","coordinates":[[-122.41,37.77],[-122.42,37.78]],"name":"loop"}',
      '{"type":"LineString","coordinates":"[redacted]","name":"loop"}'],
    ["location=37.77,-122.41 position: [37.77, -122.41] coords: [1.5, 2.5]", "location=[redacted] position: [redacted] coords: [redacted]"],
    ["GET /api/v1/gyms?lat=37.77&lng=-122.41&radius=500", "GET /api/v1/gyms?lat=[redacted]&lng=[redacted]&radius=500"],
    ["route_points=12 track_points: 3", "route_points=[redacted] track_points: [redacted]"],
  ];
  for (const [input, expected] of cases) {
    assert.equal(rum_redact(input), expected, input);
    assert.equal(rum_redact(expected), expected, `idempotent: ${expected}`);
  }
  for (const ordinary of ["the token expired; bearer credentials missing", "lane 7 of runner-a is busy (HTTP 409)",
    "commit a3f5e1c9b2d4f6a8c0e2b4d6f8a0c2e4b6d8f0a2 at /api/v1/allocations/42?wait=1", "state=running code: E42 monkey=1", "workout session_id=123 saved",
    "v1.10.0, 2.3.4 took 1.25,0.50 s", "set 3 of 5 at 102.5,7.5 kg", "p99 0.12,0.56 over 200.1234,300.5678",
    "location: [1, 2, 3, 4] position=3 latency=12.5 platform=ios relation=1", "ids 1234567,7654321 route=/api/v1/runs/*"]) {
    assert.equal(rum_redact(ordinary), ordinary);
  }
});

test("structured values lose a credential's whole value and keep ordinary fields", async () => {
  const { rum_redact_value } = await load();
  const value = { vm: { id: 7, name: "vm-7", session_id: 5, url: "/x?access_token=q" }, csrfToken: "x", list: ["Bearer Ab3.x-yz9z"], empty_token: "" };
  const expected = { vm: { id: 7, name: "vm-7", session_id: 5, url: "/x?access_token=[redacted]" }, csrfToken: "[redacted]", list: ["Bearer [redacted]"], empty_token: "" };
  assert.deepEqual(rum_redact_value(value), expected);
  assert.deepEqual(rum_redact_value(expected), expected);
  const place = { error: "sync failed", run: { id: 7, lat: 37.77, lon: -122.41, duration: 1800.5 },
    location: [37.77, -122.41], position: "37.77,-122.41", geometry: { type: "Point", coordinates: [-122.41, 37.77] },
    zone: { location: "gym" }, size: [1920, 1080.5], points: 12 };
  const placed = { error: "sync failed", run: { id: 7, lat: "[redacted]", lon: "[redacted]", duration: 1800.5 },
    location: "[redacted]", position: "[redacted]", geometry: { type: "Point", coordinates: "[redacted]" },
    zone: { location: "gym" }, size: [1920, 1080.5], points: 12 };
  assert.deepEqual(rum_redact_value(place), placed);
  assert.deepEqual(rum_redact_value(placed), placed);
});

test("URL fields keep their query and fragment with credentials redacted", async () => {
  const { rum_scrub } = await load();
  const view = { type: "view", view: { url: "https://h/q?q=term&token=t1#x", referrer: "https://h/r?a=1", performance: { lcp: { resource_url: "https://h/i.png?sig=1" } } } };
  assert.equal(rum_scrub(view, {}, {}), true);
  assert.deepEqual([view.view.url, view.view.referrer, view.view.performance.lcp.resource_url], ["https://h/q?q=term&token=[redacted]#x", "https://h/r?a=1", "https://h/i.png?sig=[redacted]"]);
  const resource = { type: "resource", view: { url: "https://h/" }, resource: { type: "fetch", url: "https://h/api?feed_url=x&api_key=k", status_code: 500 }, context: { session: "s", vm: 7 } };
  assert.equal(rum_scrub(resource, {}, {}), true);
  assert.equal(resource.resource.url, "https://h/api?feed_url=x&api_key=[redacted]");
  assert.deepEqual(resource.context, { session: "[redacted]", vm: 7 });
  const task = { type: "long_task", view: { url: "https://h/" }, long_task: { scripts: [{ source_url: "https://h/p?q=1", invoker: "https://h/p?password=1" }] } };
  rum_scrub(task, {}, {});
  assert.deepEqual(task.long_task.scripts[0], { source_url: "https://h/p?q=1", invoker: "https://h/p?password=[redacted]" });
});

test("error text keeps its message, redacts credentials and is cut to 4096 characters", async () => {
  const { rum_scrub } = await load();
  const error = {
    message: `Refused to connect to 'https://h/a?token=1' from /api/v1/x?q=term#f ${"z".repeat(5000)}`,
    stack: "at f (https://h/app.js?v=9:10:5)\nat g (/worker.js#x:1:2)",
    handling_stack: "GET /api?includes[0]=a&q=b&secret=c failed",
  };
  assert.equal(rum_scrub({ type: "error", view: { url: "https://h/" }, error }, {}, {}), true);
  assert.ok(error.message.startsWith("Refused to connect to 'https://h/a?token=[redacted]' from /api/v1/x?q=term#f z"));
  assert.equal(error.message.length, 4096);
  assert.equal(error.stack, "at f (https://h/app.js?v=9:10:5)\nat g (/worker.js#x:1:2)");
  assert.equal(error.handling_stack, "GET /api?includes[0]=a&q=b&secret=[redacted] failed");
});

test("an error whose causes hold a credential or coordinates is re-emitted redacted, once", async (t) => {
  const { calls, scripts } = page(t);
  const { rum_scrub, rum_start, rum_set_user } = await load();
  rum_set_user("42");
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  scripts[0].onload();
  const copies = () => calls.filter((call) => call[0] === "error");
  const settle = () => new Promise((resolve) => setImmediate(resolve));

  const secret = { message: "outer token=t1", type: "TypeError", stack: "TypeError: outer\n at f (https://h/app.js:1:2)", source: "source",
    causes: [{ message: "inner /api?token=secret", stack: "at g (https://h/app.js:3:4)", source: "source" }] };
  assert.equal(rum_scrub({ type: "error", view: { url: "https://h/" }, error: secret, context: { vm: 7 } }, {}, {}), false);
  await settle();
  assert.equal(copies().length, 1);
  const [, copy, context] = copies()[0];
  assert.equal(copy.message, "outer token=[redacted]");
  assert.equal(copy.name, "TypeError");
  assert.deepEqual(context, { vm: 7, error_kind: "uncaught", rum_reemitted: true,
    causes: [{ message: "inner /api?token=[redacted]", stack: "at g (https://h/app.js:3:4)" }] });

  const located = { message: "sync failed", source: "source",
    causes: [{ message: "run 7 paused at lat=37.77 lon=-122.41", stack: "", source: "source" }] };
  assert.equal(rum_scrub({ type: "error", view: { url: "https://h/" }, error: located }, {}, {}), false);
  await settle();
  assert.equal(copies().length, 2);
  assert.deepEqual(copies()[1][2].causes, [{ message: "run 7 paused at lat=[redacted] lon=[redacted]", stack: "" }]);

  // The copy itself passes; were a copy to carry such causes again, it is dropped without another copy.
  const sent = { type: "error", view: { url: "https://h/" }, context: { ...context }, error: { message: copy.message, source: "custom", stack: copy.stack } };
  assert.equal(rum_scrub(sent, {}, {}), true);
  assert.equal(sent.context.error_kind, "uncaught");
  const again = { type: "error", view: { url: "https://h/" }, context: { rum_reemitted: true }, error: { ...secret, source: "custom" } };
  assert.equal(rum_scrub(again, {}, {}), false);
  await settle();
  assert.equal(copies().length, 2);

  const clean = { message: "outer", causes: [{ message: "inner /api?q=1", source: "source" }] };
  assert.equal(rum_scrub({ type: "error", view: { url: "https://h/" }, error: clean }, {}, {}), true);
  await settle();
  assert.equal(copies().length, 2);
});

test("resources survive only when they failed or were slow", async () => {
  const { rum_scrub } = await load();
  const keep = (resource, context = {}, options = {}) =>
    rum_scrub({ type: "resource", view: { url: "https://h/" }, resource: { url: "https://h/x", ...resource } }, context, options);
  assert.equal(keep({ type: "fetch", status_code: 200, duration: 5e8 }), false);
  assert.equal(keep({ type: "image", status_code: undefined, duration: 1 }), false);
  assert.equal(keep({ type: "image", status_code: 0 }), false);
  assert.equal(keep({ type: "fetch", status_code: 0 }), true);
  assert.equal(keep({ type: "xhr", status_code: 0 }, { isAborted: true }), false);
  assert.equal(keep({ type: "fetch", status_code: 404 }), true);
  assert.equal(keep({ type: "fetch", status_code: 200, duration: 1e9 }), true);
  assert.equal(keep({ type: "other", status_code: 200, duration: 6e10 }), false);
  assert.equal(keep({ type: "other", status_code: 502 }), true);
  const long_lived = { long_lived: ["/v1/vms/*/serial"] };
  assert.equal(keep({ type: "fetch", url: "https://h/v1/vms/abc/serial?wait=1", status_code: 200, duration: 3e10 }, {}, long_lived), false);
  assert.equal(keep({ type: "fetch", url: "https://h/v1/vms/abc/serial", status_code: 503 }, {}, long_lived), true);
  assert.equal(keep({ type: "image", url: "blob:https://h/1", status_code: 500 }), false);
  assert.equal(keep({ type: "image", url: "data:image/png;base64,AA", status_code: 500 }), false);
});

test("actions are named by the nearest data-rum-action, else by the SDK's name, else by tag", async () => {
  const { rum_scrub } = await load();
  const name = (target, sdk_name = "") => {
    const event = { type: "action", view: { url: "https://h/" }, action: { target: { name: sdk_name } } };
    rum_scrub(event, { events: [{ target }] }, {});
    return event.action.target.name;
  };
  const button = element("button", { "data-rum-action": "save-profile" });
  assert.equal(name(element("span", {}, button), "Save"), "save-profile");
  assert.equal(name(element("button"), "Retire lane 7"), "Retire lane 7");
  assert.equal(name(element("button"), "token=abc123"), "token=[redacted]");
  assert.equal(name(element("div", { "data-rum-action": "<script>" })), "div");
  assert.equal(name({ nodeType: 3, parentElement: element("a") }), "a");
  assert.equal(name(undefined), "unknown");
});

test("after sign-out only views pass until the next user", async (t) => {
  page(t);
  const { rum_scrub, rum_clear_user, rum_set_user } = await load();
  const resource = () => ({ type: "resource", view: { url: "https://h/" }, resource: { type: "fetch", url: "https://h/x", status_code: 500 } });
  rum_clear_user();
  assert.equal(rum_scrub(resource(), {}, {}), false);
  assert.equal(rum_scrub({ type: "view", view: { url: "https://h/" } }, {}, {}), true);
  rum_set_user(7);
  assert.equal(rum_scrub(resource(), {}, {}), true);
});

test("start loads the bundle once and initialises the SDK with the fixed options", async (t) => {
  const { scripts, calls, warn } = page(t, "app.example:8443");
  const { rum_start, rum_set_user, rum_clear_user } = await load();
  rum_set_user("42");
  rum_start(CONFIG, "/vendor/openobserve-rum.js", { hash_routes: false, long_lived: [] });
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  assert.equal(scripts.length, 1);
  assert.equal(scripts[0].src, "/vendor/openobserve-rum.js");
  scripts[0].onload();
  const [name, options] = calls[0];
  assert.equal(name, "init");
  assert.equal(options.site, "app.example:8443");
  assert.equal(options.organizationIdentifier, "example-org");
  assert.equal(options.clientToken, "example-token");
  for (const [key, value] of Object.entries({
    applicationId: "app", service: "app", env: "test", version: "1.2.3", sessionSampleRate: 100,
    sessionReplaySampleRate: 0, sessionPersistence: "local-storage", trackAnonymousUser: false,
    telemetrySampleRate: 0, defaultPrivacyLevel: "mask-user-input", actionNameAttribute: "data-rum-action",
    trackResources: true, trackLongTasks: true, trackUserInteractions: true, compressIntakeRequests: false,
  })) assert.equal(options[key], value, key);
  assert.equal(typeof options.beforeSend, "function");
  assert.equal(options.insecureHTTP, undefined);
  assert.deepEqual(calls[1], ["setUser", { id: "42" }]);
  rum_clear_user();
  assert.deepEqual(calls.slice(2), [["consent", "granted"], ["consent", "not-granted"], ["clearUser"], ["stopSession"]]);
  assert.equal(warn.mock.callCount(), 0);
});

test("a configured site is used as given", async (t) => {
  const { scripts, calls } = page(t);
  const { rum_start } = await load();
  rum_start({ ...CONFIG, site: "rum.example:443" }, "/vendor/openobserve-rum.js", {});
  scripts[0].onload();
  assert.equal(calls[0][1].site, "rum.example:443");
});

test("a malformed setting or an empty site keeps RUM off with one warning", async (t) => {
  const bad = [
    [{ ...CONFIG, organization: "" }, "organization"],
    [{ ...CONFIG, client_token: "a b" }, "client_token"],
    [{ ...CONFIG, site: "https://rum.example" }, "site"],
    [{ ...CONFIG, site: "h:70000" }, "site"],
    [{ ...CONFIG, service: "App" }, "service"],
    [{ ...CONFIG, env: "" }, "env"],
    [{ ...CONFIG, tracing_enabled: "true" }, "tracing_enabled"],
    [{ ...CONFIG, source_revision: "A".repeat(40) }, "source_revision"],
    [{ ...CONFIG, session_sample_rate: 101 }, "session_sample_rate"],
    [null, "config"],
  ];
  for (const [config, key] of bad) {
    const { scripts, warn } = page(t);
    const { rum_start } = await load();
    rum_start(config, "/vendor/openobserve-rum.js", {});
    assert.equal(scripts.length, 0, key);
    assert.match(String(warn.mock.calls.at(-1).arguments[0]), new RegExp(`invalid ${key}$`));
  }
  const { scripts } = page(t, "");
  const { rum_start } = await load();
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  assert.equal(scripts.length, 0);
  for (const url of ["//cdn.example/x.js", "/rum/x.js", "https://h/x.js", "/vendor/../x.js"]) {
    const { scripts } = page(t);
    const { rum_start } = await load();
    rum_start(CONFIG, url, {});
    assert.equal(scripts.length, 0, url);
  }
  for (const options of [{ trace_paths: ["https://app.example/"] }, { trace_paths: ["/"] }, { source_revision: "private" },
    { error_paths: ["https://app.example/api/v1/podcasts"] }, { error_paths: ["/api/v1/x?y"] },
    { error_paths: Array(65).fill("/api/v1/podcasts") }]) {
    const { scripts } = page(t);
    const { rum_start } = await load();
    rum_start(CONFIG, "/vendor/openobserve-rum.js", options);
    assert.equal(scripts.length, 0);
  }
});

test("set_user sends the id alone and ignores anything but an integer or UUID", async (t) => {
  const { scripts, calls } = page(t);
  const { rum_start, rum_set_user } = await load();
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  scripts[0].onload();
  rum_set_user("3f2b8c1e-9d4a-4f6b-8e2a-1c5d7e9f0a1b");
  rum_set_user("someone@example.test");
  rum_set_user(-1);
  assert.deepEqual(calls.slice(1), [["setUser", { id: "3f2b8c1e-9d4a-4f6b-8e2a-1c5d7e9f0a1b" }], ["consent", "granted"]]);
});

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

// A small tarball with the two members the script takes, and a pin that names its bytes.
function fixture() {
  const dir = mkdtempSync(join(tmpdir(), "rum-sdk-"));
  mkdirSync(join(dir, "src/package/bundle"), { recursive: true });
  mkdirSync(join(dir, "cache"));
  writeFileSync(join(dir, "src/package/bundle/openobserve-rum.js"), "globalThis.O2_RUM = {};\n");
  writeFileSync(join(dir, "src/package/LICENSE"), "fixture licence\n");
  const tar = spawnSync("tar", ["-czf", join(dir, "sdk.tgz"), "-C", join(dir, "src"), "package"]);
  assert.equal(tar.status, 0, String(tar.stderr));
  const values = {
    package: "@example/rum",
    version: "1.0.0",
    tarball_sha256: sha256(readFileSync(join(dir, "sdk.tgz"))),
    bundle_sha256: sha256("globalThis.O2_RUM = {};\n"),
    license_sha256: sha256("fixture licence\n"),
  };
  return { dir, values };
}

function run(dir, values, env = {}) {
  const pin = join(dir, "rum-sdk.toml");
  writeFileSync(pin, Object.entries(values).map(([k, v]) => `${k} = "${v}"\n`).join(""));
  return spawnSync("sh", [fetch_script, pin, join(dir, "out")], {
    env: { PATH: process.env.PATH, RUM_SDK_CACHE: join(dir, "cache"), npm_config_registry: "https://registry.invalid/", ...env },
    encoding: "utf8",
  });
}

test("the fetch script writes the pinned members from a cached tarball", () => {
  const { dir, values } = fixture();
  writeFileSync(join(dir, "cache", `${values.tarball_sha256}.tgz`), readFileSync(join(dir, "sdk.tgz")));
  const result = run(dir, values);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(join(dir, "out/openobserve-rum.js"), "utf8"), "globalThis.O2_RUM = {};\n");
  assert.equal(readFileSync(join(dir, "out/openobserve-rum-LICENSE"), "utf8"), "fixture licence\n");
});

test("the fetch script refuses other bytes, a non-HTTPS registry and a malformed pin", () => {
  const other = fixture();
  writeFileSync(join(other.dir, "cache", `${other.values.tarball_sha256}.tgz`), "not the pinned tarball");
  const tarball = run(other.dir, other.values);
  assert.equal(tarball.status, 1);
  assert.match(tarball.stderr, /other bytes than the pin/);
  assert.equal(existsSync(join(other.dir, "cache", `${other.values.tarball_sha256}.tgz`)), false);

  const member = fixture();
  writeFileSync(join(member.dir, "cache", `${member.values.tarball_sha256}.tgz`), readFileSync(join(member.dir, "sdk.tgz")));
  const bundle = run(member.dir, { ...member.values, bundle_sha256: sha256("other bundle") });
  assert.equal(bundle.status, 1);
  assert.match(bundle.stderr, /bundle has other bytes/);
  assert.equal(existsSync(join(member.dir, "out/openobserve-rum.js")), false);

  const registry = fixture();
  const plain = run(registry.dir, registry.values, { npm_config_registry: "http://registry.invalid/" });
  assert.equal(plain.status, 2);
  assert.match(plain.stderr, /https:\/\/ URL/);

  const pin = fixture();
  const malformed = run(pin.dir, { ...pin.values, tarball_sha256: "abc" });
  assert.equal(malformed.status, 2);
});

test("the committed pin is well formed", () => {
  const pin = readFileSync(new URL("../rum-sdk.toml", import.meta.url), "utf8");
  for (const key of ["tarball_sha256", "bundle_sha256", "license_sha256"]) {
    assert.match(pin, new RegExp(`^${key} = "[0-9a-f]{64}"$`, "m"), key);
  }
  assert.match(pin, /^package = "@openobserve\/browser-rum"$/m);
});


test("SDK consent stays denied through load/sign-out races and stops before identity replacement", async (t) => {
  const { calls, scripts } = page(t);
  const { rum_start, rum_set_user, rum_clear_user } = await load();
  rum_set_user("42");
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  rum_clear_user();
  scripts[0].onload();
  assert.equal(calls[0][1].trackingConsent, "not-granted");
  assert.equal(calls[0][1].propagateTraceBaggage, false);
  assert.equal(calls.some((call) => call[0] === "consent" && call[1] === "granted"), false);
  rum_set_user("43");
  assert.deepEqual(calls.slice(-2), [["setUser", { id: "43" }], ["consent", "granted"]]);
  rum_set_user("44");
  assert.deepEqual(calls.slice(-5), [["consent", "not-granted"], ["clearUser"], ["stopSession"], ["setUser", { id: "44" }], ["consent", "granted"]]);
});

test("W3C context is limited to opted-in HTTPS API origins and carries no identity baggage", async (t) => {
  const { calls, scripts } = page(t);
  const { rum_start, rum_set_user, rum_clear_user } = await load();
  rum_set_user("42");
  rum_start({ ...CONFIG, tracing_enabled: true, source_revision: "a".repeat(40) }, "/vendor/openobserve-rum.js", { trace_paths: ["/api/v1/"], source_revision: "b".repeat(40) });
  scripts[0].onload();
  const options = calls[0][1];
  const rule = options.allowedTracingUrls[0];
  assert.deepEqual(rule.propagatorTypes, ["tracecontext"]);
  assert.equal(options.propagateTraceBaggage, false);
  assert.equal(rule.match("https://app.example/api/v1/podcasts"), true);
  for (const url of ["https://app.example.evil/api/v1/podcasts", "https://app.example:8443/api/v1/podcasts", "http://app.example/api/v1/podcasts", "https://user:secret@app.example/api/v1/podcasts", "/api/v1/auth/login", "/api/v1/login", "/api/v1/logout", "/api/v1/%61uth/login", "/api/v1/rum/native/intake", "/rum/v1/default/rum", "/healthz"]) {
    assert.equal(rule.match(url), false, url);
  }
  assert.deepEqual(calls.filter((call) => call[0] === "context"), [
    ["context", "server_source_revision", "a".repeat(40)], ["context", "source_revision", "b".repeat(40)],
  ]);
  rum_clear_user();
  assert.equal(rule.match("/api/v1/podcasts"), false);
});

test("older callers stay tracing-off and cannot label a client with the server revision", async (t) => {
  const { calls, scripts } = page(t);
  const { rum_start, rum_set_user } = await load();
  rum_set_user("42");
  rum_start({ ...CONFIG, source_revision: "a".repeat(40) }, "/vendor/openobserve-rum.js", {});
  scripts[0].onload();
  assert.deepEqual(calls[0][1].allowedTracingUrls, []);
  assert.equal(calls.some((call) => call[0] === "context" && call[1] === "source_revision"), false);
});

test("fast resources retain validated server response links with explicit sampling", async (t) => {
  page(t);
  const { rum_set_user, rum_scrub } = await load();
  rum_set_user("42");
  const options = { tracing_enabled: true, trace_paths: ["/api/v1/"] };
  const make = () => ({ type: "resource", resource: { type: "fetch", url: "https://app.example/api/v1/podcasts?query=private", status_code: 200, duration: 1 } });
  const context = (flags) => ({ response: { url: "https://app.example/api/v1/podcasts", headers: { get: () => `00-0123456789abcdef0123456789abcdef-0123456789abcdef-${flags}` } } });
  t.mock.method(Math, "random", () => 0.9);
  const sampled = make();
  assert.equal(rum_scrub(sampled, context("01"), options), true);
  assert.equal(sampled.context.trace_link_kind, "server_response");
  assert.equal(sampled.context.server_span_id, "0123456789abcdef");
  assert.equal(sampled.resource.url, "https://app.example/api/v1/podcasts?query=private");
  assert.equal(rum_scrub(make(), context("00"), options), false);
  assert.equal(rum_scrub(make(), context("01"), { ...options, tracing_enabled: false }), false);
  const redirected = context("01");
  redirected.response.url = "https://other.example/api/v1/podcasts";
  assert.equal(rum_scrub(make(), redirected, options), false);
  Math.random.mock.mockImplementation(() => 0.01);
  assert.equal(rum_scrub(make(), context("00"), options), true);
});

test("XHR links validate final origin and strict nonzero W3C response context", async (t) => {
  page(t);
  const { rum_set_user, rum_scrub } = await load();
  rum_set_user("42");
  const options = { tracing_enabled: true, trace_paths: ["/api/v1/"] };
  const make = () => ({ type: "resource", resource: { type: "xhr", url: "/api/v1/podcasts", status_code: 200, duration: 1 } });
  const parent = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
  const context = (header, responseURL = "https://app.example/api/v1/podcasts") => ({ xhr: { responseURL, getResponseHeader: () => header } });
  t.mock.method(Math, "random", () => 0.9);
  assert.equal(rum_scrub(make(), context(parent), options), true);
  for (const url of ["https://app.example.evil/api/v1/podcasts", "https://app.example:444/api/v1/podcasts", "https://other.example/api/v1/podcasts"]) {
    assert.equal(rum_scrub(make(), context(parent, url), options), false, url);
  }
  for (const header of [parent.toUpperCase(), parent + "," + parent, parent.replace("0123456789abcdef0123456789abcdef", "0".repeat(32)), parent.replace("-0123456789abcdef-", "-0000000000000000-"), "01" + parent.slice(2)]) {
    assert.equal(rum_scrub(make(), context(header), options), false, header);
  }
});

test("the logging bridge sends the real message and fields, redacted, only in the current opted-in session", async (t) => {
  const { calls, scripts } = page(t);
  const { rum_start, rum_set_user, rum_clear_user, rum_report_error } = await load();
  const fields = JSON.stringify({ http_status: "503", http_method: "POST", url: "/api/v1/hot/7/retire?token=t1&force=1", server_error: "lane 7 busy", error_kind: "panic", "Bad Key": "x" });
  const report = () => rum_report_error("server", "flanforge_webui_api_client::server", "POST /api/v1/hot/7/retire?token=t1&force=1 failed with HTTP 503: lane 7 busy", fields, "/build/private/webui/api-client/src/fetch.rs", 42, 3);
  assert.equal(report(), false);
  assert.equal(scripts.length, 0);
  rum_set_user("42");
  rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  assert.equal(report(), false);
  scripts[0].onload();
  assert.equal(calls[0][1].sessionReplaySampleRate, 0);
  assert.equal(report(), true);
  const errors = calls.filter((call) => call[0] === "error");
  assert.equal(errors.length, 1);
  assert.equal(errors[0][1].message, "POST /api/v1/hot/7/retire?token=[redacted]&force=1 failed with HTTP 503: lane 7 busy");
  assert.deepEqual(errors[0][2], { http_status: 503, http_method: "POST", url: "/api/v1/hot/7/retire?token=[redacted]&force=1", server_error: "lane 7 busy",
    error_kind: "server", error_target: "flanforge_webui_api_client::server", source_file: "webui/api-client/src/fetch.rs", source_line: 42, source_column: 3 });
  assert.equal(errors[0][1].stack.includes("/build/private"), false);
  assert.equal(rum_report_error("rust_error", "x::y", "m", "", "", 1, 1), false);
  rum_clear_user();
  assert.equal(report(), false);
  rum_set_user("43");
  assert.equal(report(), true);
  assert.equal(calls.filter((call) => call[0] === "error").length, 2);
  for (let index = 0; index < 19; index++) assert.equal(report(), true);
  assert.equal(report(), false);
  rum_clear_user();
  assert.equal(report(), false);
});

test("bridge errors keep their message and context, with credentials redacted and console copies dropped", async (t) => {
  page(t);
  const { rum_scrub } = await load();
  const error = { type: "error", error: { source: "custom", type: "RustClientError", message: "panicked: vm 7 has no lane, password=hunter2", stack: "RustClientError: panicked\n at x (webui/app/src/main.rs:12:1)" }, context: { error_kind: "panic", error_target: "flanforge_webui_logging::panic", source_file: "webui/app/src/main.rs", source_line: 12, source_revision: "a".repeat(40), token: "secret", vm: "7" } };
  assert.equal(rum_scrub(error, {}, {}), true);
  assert.equal(error.error.message, "panicked: vm 7 has no lane, password=[redacted]");
  assert.match(error.error.stack, /webui\/app\/src\/main.rs:12:1/);
  assert.deepEqual(error.context, { error_kind: "panic", error_target: "flanforge_webui_logging::panic", source_file: "webui/app/src/main.rs", source_line: 12, source_revision: "a".repeat(40), token: "[redacted]", vm: "7" });
  assert.equal(JSON.stringify(error).includes("secret"), false);
  assert.equal(rum_scrub({ type: "error", error: { source: "console", message: "same Rust error" } }, {}, {}), false);
  const custom = { type: "error", error: { source: "custom", message: "ad hoc message" } };
  assert.equal(rum_scrub(custom, {}, {}), true);
  assert.equal(custom.context.error_kind, "local");
});

test("SDK window and rejection errors keep their message and stack, redacted", async (t) => {
  page(t);
  const { rum_scrub } = await load();
  const event = { type: "error", error: { source: "source", type: "TypeError", message: "x is undefined in lane 7", stack: "TypeError: x\n at render (https://app.example/assets/client.js?token=secret:12:3)\n at wasm (https://app.example/assets/client_bg.wasm:wasm-function[12]:0xa0)", handling_stack: "at h" }, context: { user_email: "someone@example.invalid" } };
  assert.equal(rum_scrub(event, {}, {}), true);
  assert.equal(event.error.message, "x is undefined in lane 7");
  assert.equal(event.error.stack, "TypeError: x\n at render (https://app.example/assets/client.js?token=[redacted]:12:3)\n at wasm (https://app.example/assets/client_bg.wasm:wasm-function[12]:0xa0)");
  assert.deepEqual(event.context, { user_email: "someone@example.invalid", error_kind: "uncaught" });
  for (const value of [{ component_stack: "at App" }, { type: "CustomError" }]) {
    assert.equal(rum_scrub({ type: "error", error: { source: "source", message: "m", ...value } }, {}, {}), true);
  }
});


function sdk_error(original, source = "source", resource) {
  return { type: "error", error: { source, type: original.name, message: original.message, stack: original.stack, resource } };
}

test("error groups follow kind, route, method, status and throw site, never the message", async (t) => {
  page(t);
  const { rum_scrub } = await load();
  const options = { error_paths: ["/api/v1/hot/*/retire", "/api/v1/users"] };
  const scrub = (error, context) => {
    const event = { type: "error", error, context };
    assert.equal(rum_scrub(event, {}, options), true);
    return event;
  };
  const uncaught = (type, file, message = "m") => scrub({ source: "source", type, message, stack: `${type}: ${message}\n at f (https://app.example/assets/${file}?v=1:12:3)` }).error.fingerprint;
  const type_error = uncaught("TypeError", "a.js");
  assert.notEqual(type_error, uncaught("RangeError", "a.js"));
  assert.notEqual(type_error, uncaught("TypeError", "b.js"));
  assert.equal(type_error, uncaught("TypeError", "a.js", "another message"));

  const resource = { method: "POST", status_code: 503, url: "/api/v1/hot/7/retire?token=secret" };
  const network = (changes = {}) => scrub({ source: "network", message: "failed", resource: { ...resource, ...changes } });
  const retire = network();
  assert.deepEqual(retire.context, { error_kind: "server", http_status: 503, http_method: "POST", url: "/api/v1/hot/7/retire?token=[redacted]", route: "/api/v1/hot/*/retire" });
  assert.equal(retire.error.fingerprint, network({ url: "/api/v1/hot/9/retire" }).error.fingerprint);
  assert.notEqual(retire.error.fingerprint, network({ method: "GET" }).error.fingerprint);
  assert.notEqual(retire.error.fingerprint, network({ status_code: 500 }).error.fingerprint);
  assert.notEqual(retire.error.fingerprint, network({ url: "/api/v1/users" }).error.fingerprint);
  assert.equal(network({ status_code: 0 }).context.error_kind, "transport");
  assert.equal(network({ url: "/api/v1/warm-images/0123456789abcdef0123/reap" }).context.route, "/api/v1/warm-images/*/reap");
  assert.equal(network({ url: "https://other.example/v1/x/42" }).context.route, "https://other.example/v1/x/*");

  const bridge = (context) => scrub({ source: "custom", message: "m" }, context).error.fingerprint;
  const server = { error_kind: "server", error_target: "c::server", http_method: "GET", http_status: 500, url: "/api/v1/users", source_file: "webui/api-client/src/fetch.rs", source_line: 9 };
  assert.notEqual(bridge(server), bridge({ ...server, url: "/api/v1/hot/1/retire" }));
  assert.equal(bridge(server), bridge({ ...server, url: "/api/v1/users?page=2" }));
  const local = { error_kind: "local", error_target: "c::decode", source_file: "webui/a.rs", source_line: 9 };
  assert.notEqual(bridge(local), bridge({ ...local, source_line: 10 }));
  assert.notEqual(bridge(local), bridge({ ...local, error_kind: "panic" }));
  assert.notEqual(bridge({ ...local, url: "/api/v1/users" }), bridge({ ...local, url: "/api/v1/hot" }));
});

// One Wasm function can report a Rust panic or trap independently on another invocation.
function wasm_errors(panic) {
  const text = (value) => [value.length, ...Buffer.from(value)];
  const section = (id, bytes) => [id, bytes.length, ...bytes];
  const body = [0, 0x20, 0, 0x04, 0x40, 0x10, 0, 0x0b, 0, 0x0b];
  const bytes = Uint8Array.from([0, 97, 115, 109, 1, 0, 0, 0,
    ...section(1, [2, 0x60, 0, 0, 0x60, 1, 0x7f, 0]),
    ...section(2, [1, ...text("env"), ...text("panic"), 0, 0]),
    ...section(3, [1, 1]),
    ...section(7, [1, ...text("run"), 0, 1]),
    ...section(10, [1, body.length, ...body])]);
  return new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { panic } }).exports;
}

test("explicit panic reports and independent Wasm errors remain visible while console copies are dropped", async (t) => {
  const { calls, scripts } = page(t);
  const rum = await load();
  rum.rum_set_user("42");
  rum.rum_start(CONFIG, "/vendor/openobserve-rum.js", {});
  scripts[0].onload();
  const before_send = calls[0][1].beforeSend;
  const events = [];
  const collect = (error, source, context) => {
    const event = { ...sdk_error(error, source), context };
    if (before_send(event, { error })) events.push(event);
  };
  globalThis.O2_RUM.addError = (error, context) => collect(error, "custom", context);
  const wasm = wasm_errors(() => rum.rum_report_error("panic", "webui::panic", "index out of bounds", "", "webui/app/src/main.rs", 12, 3));
  for (const report_panic of [1, 0]) {
    assert.throws(() => wasm.run(report_panic), (error) => {
      assert.ok(error instanceof WebAssembly.RuntimeError);
      collect(error, "source");
      return true;
    });
  }
  assert.deepEqual(events.map((event) => event.context.error_kind), ["panic", "uncaught", "uncaught"]);
  assert.equal(events[0].error.message, "index out of bounds");
  collect(new Error("the local panic console copy"), "console");
  assert.equal(events.length, 3);
});
