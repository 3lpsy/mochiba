// RUM contract v3: start the pinned OpenObserve browser SDK from settings the app's server sends, and redact every
// event before it leaves the page. Each app carries this file byte for byte; a test pins its SHA-256.

const ORGANIZATION = /^[A-Za-z0-9_-]{1,64}$/;
const CLIENT_TOKEN = /^[A-Za-z0-9_-]{1,128}$/;
const NAME = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const VERSION = /^[0-9A-Za-z][0-9A-Za-z.+_-]{0,63}$/;
const SOURCE_REVISION = /^[0-9a-f]{40}$/;
const LABEL = "[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?";
const SITE = new RegExp(`^${LABEL}(?:\\.${LABEL})*(?::([0-9]{1,5}))?$`);
const BUNDLE_PATH = /^\/(?!\/|rum\/)[A-Za-z0-9._/-]+\.js$/;
const LONG_LIVED = /^\/[A-Za-z0-9._~*/-]{0,200}$/;
const USER_ID = /^(?:[0-9]{1,19}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i;
const ACTION_NAME = /^[A-Za-z0-9 _.:-]{1,64}$/;
const MESSAGE_LIMIT = 4096;
const STACK_LIMIT = 16_384;
const SLOW_NANOSECONDS = 1e9;
// Kinds the app's bridge reports; the SDK's own errors become `uncaught`, `transport` or `server`.
const ERROR_KINDS = new Set(["local", "server", "transport", "panic"]);
const ERROR_TARGET = /^[A-Za-z_][A-Za-z0-9_:]{0,127}$/;
const ERROR_FIELD = /^[a-z][a-z0-9_]{0,63}$/;
const REDACTED = "[redacted]";

// Credentials and GPS coordinates are the only things redacted: names a credential hides under, then token shapes
// found anywhere.
// Auth sessions only: `session`, `session_token` and `sessionid` cookies go, a record's `session_id` is data.
const SECRET_NAME = /(?:^|[_.-])(?:token|secret|password|passwd|pwd|passphrase|auth|authorization|session|sessionid|sessid|jsessionid|phpsessid|sid|cookie|csrf|xsrf|signature|sig|credential|credentials|apikey|otp)$|^(?:(?:.*[_.-])?(?:api|private|access|secret|signing|session|auth)[_.-]?)?key$/;
// OAuth callbacks carry their code and state in the URL; elsewhere `code` and `state` are ordinary data.
const SECRET_PARAM = /^(?:code|state)$/;
const HEADER_LINE = /^(\s*(?:proxy-)?(?:authorization|cookie|set-cookie)\s*:\s*)\S.*$/gim;
// A scheme word followed by a value with a digit, capital or symbol: `Bearer`, `Basic`, Forgejo's `token`.
const SCHEME_CREDENTIAL = /\b([Bb]earer|BEARER|[Bb]asic|BASIC|[Tt]oken|TOKEN)(\s+)(?=[A-Za-z0-9._~+/=:-]*[0-9A-Z._~+/=:-])[A-Za-z0-9._~+/=:-]{8,}/g;
const JWT = /\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*/g;
const TOKEN_PREFIX = /\b(?:lfg_[A-Za-z0-9_-]{16,}|hv[sbr]\.[A-Za-z0-9_-]{16,}|tk_[A-Za-z0-9]{16,}|gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|glpat-[A-Za-z0-9_-]{16,}|sk-[A-Za-z0-9_-]{16,}|fgb_[A-Za-z0-9_-]{16,})/g;
const USERINFO = /\b([a-z][a-z0-9+.-]*:\/\/)[^\s/@"'`<>]+@/gi;
// A value ends before a stack frame's `:line:column` so the frame keeps its location.
const URL_PARAM = /([?#&])([^=&#?\s"'`<>()]{1,64})=((?:(?!(?::[0-9]+){1,2}(?:[)\s]|$))[^&#\s"'`<>()])*)/g;
// GPS coordinates are the second thing redacted, value only: the key, line and event are kept.
const GEO_NAME = /(?:^|[_.-])(?:lat|lon|lng|latitude|longitude|coord|coords|coordinates|latlng|latlon|waypoints|polyline|(?:route|track)[_.-]?points?)$/;
// A place name's value is redacted only when it holds coordinates.
const PLACE_NAME = /^(?:location|position)$/;
// A decimal pair in range; bare in text it needs four decimals each, after a place or coordinate key any.
const GEO_PAIR = /(?<![A-Za-z0-9_.-])(-?[0-9]{1,3})\.([0-9]+)\s*,\s*(-?[0-9]{1,3})\.([0-9]+)(?![A-Za-z0-9_.])/g;
const GEO_CONTEXT = /(?:^|[^A-Za-z0-9_])(?:location|position|coord|coords|coordinates|latlng|latlon)["']?\s*[:=]\s*["'[(]?\s*$/i;
const GEO_ARRAY_KEY = /(["']?)\b([A-Za-z][A-Za-z0-9_.-]{0,63})\1\s*[:=]\s*(?=\[)/g;
const KEY_VALUE = /(["']?)\b([A-Za-z][A-Za-z0-9_.-]{0,63})\1(\s*[:=]\s*)("(?:[^"\\]|\\.)*"|'[^']*'|[^\s&,;{}[\]"'<>()][^\s&,;}\]"'<>()]*)/g;

// `user` is undefined until the app names one, a string to set, or null once cleared.
const state = { started: false, sdk: null, user: undefined, signed_out: false, error_window: 0, errors: 0 };
const patterns = new Map();

// Load the bundle once and start the SDK, or stay off with one warning when any setting is malformed.
export function rum_start(config, bundle_url, options) {
  try {
    if (state.started) return;
    const problem = invalid_setting(config, bundle_url, options);
    if (problem) {
      console.warn(`rum: off, invalid ${problem}`);
      return;
    }
    // Without a site the SDK posts to its vendor's default host, so an empty one never reaches init.
    const site = config.site || globalThis.location?.host || "";
    if (!site) {
      console.warn("rum: off, no site");
      return;
    }
    state.started = true;
    const script = document.createElement("script");
    script.src = bundle_url;
    script.async = true;
    script.onload = () => init(config, site, options);
    script.onerror = () => console.warn("rum: off, the SDK bundle did not load");
    document.head.appendChild(script);
  } catch (error) {
    console.warn(`rum: off, ${error && error.message}`);
  }
}

// Name the signed-in user by an opaque id only; the SDK lets no beforeSend change `usr`.
export function rum_set_user(id) {
  const value = Number.isSafeInteger(id) && id >= 0 ? String(id) : id;
  if (typeof value !== "string" || !USER_ID.test(value)) {
    console.warn("rum: ignored an invalid user id");
    return;
  }
  if (typeof state.user === "string" && state.user !== value) rum_clear_user();
  state.signed_out = false;
  state.user = value;
  apply_user();
}

// Deny new collection before changing identity. The SDK may flush previously buffered events on expiry.
export function rum_clear_user() {
  state.signed_out = true;
  state.user = null;
  state.errors = 0;
  state.error_window = 0;
  apply_user();
}

// The app's errors carry their real message and fields; credentials are redacted before the event leaves the page.
// `fields` is a JSON object string (`http_status`, `http_method`, `url`, `server_error`, ids), or empty.
export function rum_report_error(kind, target, message, fields, file, line, column) {
  if (!state.sdk || state.signed_out || typeof state.user !== "string" ||
      !ERROR_KINDS.has(kind) || !matches(ERROR_TARGET, target) || typeof state.sdk.addError !== "function") return false;
  const now = Date.now();
  if (now - state.error_window >= 60_000) { state.error_window = now; state.errors = 0; }
  if (state.errors >= 20) return false;
  state.errors++;
  const context = { ...error_fields(fields), error_kind: kind, error_target: target };
  const path = source_path(file);
  if (path) context.source_file = path;
  if (Number.isInteger(line) && line > 0 && line <= 10_000_000) context.source_line = line;
  if (Number.isInteger(column) && column > 0 && column <= 1_000_000) context.source_column = column;
  // Redact before cutting, so a cut never leaves a partial credential the patterns no longer recognize.
  const error = new Error(cut(rum_redact(typeof message === "string" && message ? message : kind), MESSAGE_LIMIT));
  error.name = "RustClientError";
  error.stack = rust_stack(error.message, context);
  try { state.sdk.addError(error, rum_redact_value(context)); return true; } catch { return false; }
}

// The one redaction every RUM path takes: credentials, session tokens and GPS coordinates go, everything else
// is sent. Idempotent.
export function rum_redact(text) {
  if (typeof text !== "string") return text;
  return redact_pairs(redact_geo_pairs(redact_geo_arrays(text
    .replace(HEADER_LINE, (_, head) => head + REDACTED)
    .replace(JWT, REDACTED)
    .replace(TOKEN_PREFIX, REDACTED)
    .replace(SCHEME_CREDENTIAL, (_, scheme, space) => scheme + space + REDACTED)
    .replace(USERINFO, (_, scheme) => scheme + REDACTED + "@")
    .replace(URL_PARAM, (found, lead, name, value) =>
      value && value !== REDACTED && is_secret_param(name) ? `${lead}${name}=${REDACTED}` : found))));
}

// A coordinate key's numeric array (GeoJSON `coordinates`, `location: [lat, lon]`) becomes one redacted value.
function redact_geo_arrays(text) {
  let out = "";
  let copied = 0;
  let found;
  GEO_ARRAY_KEY.lastIndex = 0;
  while ((found = GEO_ARRAY_KEY.exec(text))) {
    const [all, quote, name] = found;
    const start = found.index + all.length;
    const end = numeric_array_end(text, start);
    if (end < 0) continue;
    const array = text.slice(start, end);
    if (!is_geo_name(name) && !(PLACE_NAME.test(name.toLowerCase()) && is_coordinate_list(array))) continue;
    out += text.slice(copied, start) + (quote ? `"${REDACTED}"` : REDACTED);
    copied = GEO_ARRAY_KEY.lastIndex = end;
  }
  return out + text.slice(copied);
}

// The end of a balanced array of numbers starting at `start`, or -1.
function numeric_array_end(text, start) {
  let depth = 0;
  let digits = false;
  for (let at = start; at < text.length; at++) {
    const char = text[at];
    if (char === "[") depth++;
    else if (char === "]") { if (--depth === 0) return digits ? at + 1 : -1; }
    else if (/[0-9]/.test(char)) digits = true;
    else if (!/[\s.,eE+-]/.test(char)) return -1;
  }
  return -1;
}

// Two or three numbers whose first two are a latitude and longitude in either order.
function is_coordinate_list(array) {
  const numbers = array.replace(/[[\]]/g, " ").split(",").map((part) => part.trim());
  if (numbers.length < 2 || numbers.length > 3 || !numbers.every((part) => /^-?[0-9]+(?:\.[0-9]+)?$/.test(part))) return false;
  return is_coordinate(Number(numbers[0]), Number(numbers[1]));
}

function is_coordinate(first, second) {
  const lat_lon = Math.abs(first) <= 90 && Math.abs(second) <= 180;
  return lat_lon || (Math.abs(first) <= 180 && Math.abs(second) <= 90);
}

// `37.77490,-122.41940` anywhere, or `location=37.77,-122.41`: the pair becomes one redacted value.
function redact_geo_pairs(text) {
  return text.replace(GEO_PAIR, (found, first, first_decimals, second, second_decimals, offset) => {
    const precise = first_decimals.length >= 4 && second_decimals.length >= 4;
    const keyed = GEO_CONTEXT.test(text.slice(Math.max(0, offset - 40), offset));
    const in_range = is_coordinate(Number(`${first}.${first_decimals}`), Number(`${second}.${second_decimals}`));
    return in_range && (precise || keyed) ? REDACTED : found;
  });
}

// An ordinary pair consumes only its key and separator, so the scan goes on into its value and
// `error: password: x` or `msg: "token=x"` still loses `x`. A credential's value is consumed and redacted.
function redact_pairs(text) {
  let out = "";
  let copied = 0;
  let found;
  KEY_VALUE.lastIndex = 0;
  while ((found = KEY_VALUE.exec(text))) {
    const [all, , name, , value] = found;
    const value_start = found.index + all.length - value.length;
    if (!is_hidden_name(name) || unquote(value) === REDACTED) {
      KEY_VALUE.lastIndex = value_start;
      continue;
    }
    out += text.slice(copied, value_start) + requote(value);
    copied = KEY_VALUE.lastIndex = found.index + all.length;
  }
  return out + text.slice(copied);
}

// Structured data: a value under a credential's or coordinate's name goes whole, as does a place holding
// coordinates; every other string goes through `rum_redact`.
export function rum_redact_value(value, depth = 0) {
  if (typeof value === "string") return rum_redact(value);
  if (!value || typeof value !== "object") return value;
  if (depth >= 8) return REDACTED;
  if (Array.isArray(value)) return value.map((item) => rum_redact_value(item, depth + 1));
  const out = {};
  for (const [key, item] of Object.entries(value)) {
    const hidden = item != null && item !== "" && (is_hidden_name(key) || is_place_with_coordinates(key, item));
    out[key] = hidden ? REDACTED : rum_redact_value(item, depth + 1);
  }
  return out;
}

// The beforeSend hook. The SDK reverts any change outside its modifiable fields, so fields are replaced, never removed.
export function rum_scrub(event, context, options) {
  if (state.signed_out && event.type !== "view") return false;
  if (event.view) {
    event.view.url = rum_redact(event.view.url);
    event.view.referrer = rum_redact(event.view.referrer);
  }
  if (event.context && typeof event.context === "object") event.context = rum_redact_value(event.context);
  switch (event.type) {
    case "view": {
      const lcp = event.view?.performance?.lcp;
      if (lcp) lcp.resource_url = rum_redact(lcp.resource_url);
      return true;
    }
    case "resource": {
      const trace = server_trace(event.resource?.url, context, options);
      if (!keeps_resource(event.resource, context, options, trace)) return false;
      event.resource.url = rum_redact(event.resource.url);
      if (trace) event.context = { ...event.context, server_trace_id: trace.trace_id, server_span_id: trace.span_id, trace_link_kind: "server_response" };
      return true;
    }
    case "error":
      return scrub_error(event, options);
    case "long_task":
      for (const script of event.long_task?.scripts || []) {
        script.source_url = rum_redact(script.source_url);
        script.invoker = rum_redact(script.invoker);
      }
      return true;
    case "action":
      if (event.action?.target) event.action.target.name = action_name(context?.events?.[0]?.target, event.action.target.name);
      return true;
    default:
      return true;
  }
}

function init(config, site, options) {
  const sdk = globalThis.O2_RUM;
  if (!sdk || typeof sdk.init !== "function" || typeof sdk.setTrackingConsent !== "function") {
    console.warn("rum: off, the SDK bundle defines no O2_RUM");
    return;
  }
  const scrub_options = {
    long_lived: options.long_lived || [],
    trace_paths: options.trace_paths || [], tracing_enabled: config.tracing_enabled === true,
    error_paths: options.error_paths || [],
  };
  sdk.init({
    applicationId: config.service,
    service: config.service,
    env: config.env,
    version: config.version,
    site,
    organizationIdentifier: config.organization,
    clientToken: config.client_token,
    sessionSampleRate: config.session_sample_rate,
    sessionReplaySampleRate: 0,
    trackingConsent: "not-granted",
    propagateTraceBaggage: false,
    traceSampleRate: 100,
    traceContextInjection: "all",
    allowedTracingUrls: config.tracing_enabled === true
      ? [{ match: (url) => is_trace_url(url, scrub_options), propagatorTypes: ["tracecontext"] }] : [],
    sessionPersistence: "local-storage",
    trackAnonymousUser: false,
    telemetrySampleRate: 0,
    // Inputs stay masked; action names may use the clicked element's text.
    defaultPrivacyLevel: "mask-user-input",
    actionNameAttribute: "data-rum-action",
    trackResources: true,
    trackLongTasks: true,
    trackUserInteractions: true,
    compressIntakeRequests: false,
    // A scrub that throws drops the event rather than letting the SDK send it unscrubbed.
    beforeSend: (event, context) => {
      try {
        return rum_scrub(event, context, scrub_options);
      } catch {
        return false;
      }
    },
  });
  state.sdk = sdk;
  if (typeof config.source_revision === "string") sdk.setGlobalContextProperty("server_source_revision", config.source_revision);
  if (typeof options.source_revision === "string") sdk.setGlobalContextProperty("source_revision", options.source_revision);
  apply_user();
}

function apply_user() {
  if (!state.sdk) return;
  if (typeof state.user === "string") {
    state.sdk.setUser({ id: state.user });
    state.sdk.setTrackingConsent("granted");
  } else if (state.user === null) {
    state.sdk.setTrackingConsent("not-granted");
    state.sdk.clearUser();
    state.sdk.stopSession();
  }
}

function invalid_setting(config, bundle_url, options) {
  if (!config || typeof config !== "object") return "config";
  if (!matches(ORGANIZATION, config.organization)) return "organization";
  if (!matches(CLIENT_TOKEN, config.client_token)) return "client_token";
  if (typeof config.site !== "string" || (config.site !== "" && !is_site(config.site))) return "site";
  if (!matches(NAME, config.service)) return "service";
  if (!matches(NAME, config.env)) return "env";
  if (!matches(VERSION, config.version)) return "version";
  if (config.tracing_enabled !== undefined && typeof config.tracing_enabled !== "boolean") return "tracing_enabled";
  if (config.source_revision != null && !matches(SOURCE_REVISION, config.source_revision)) return "source_revision";
  const rate = config.session_sample_rate;
  if (!Number.isInteger(rate) || rate < 0 || rate > 100) return "session_sample_rate";
  if (!matches(BUNDLE_PATH, bundle_url) || bundle_url.includes("..")) return "bundle_url";
  if (!options || typeof options !== "object") return "options";
  if (options.source_revision != null && !matches(SOURCE_REVISION, options.source_revision)) return "source_revision";
  if (options.hash_routes !== undefined && typeof options.hash_routes !== "boolean") return "hash_routes";
  const long_lived = options.long_lived ?? [];
  if (!Array.isArray(long_lived) || long_lived.length > 32) return "long_lived";
  if (!long_lived.every((pattern) => matches(LONG_LIVED, pattern))) return "long_lived";
  const trace_paths = options.trace_paths ?? [];
  if (!Array.isArray(trace_paths) || trace_paths.length > 8 ||
      !trace_paths.every((path) => typeof path === "string" && path.length <= 128 && /^\/(?:[A-Za-z0-9_-]+\/)+$/.test(path))) return "trace_paths";
  const error_paths = options.error_paths ?? [];
  if (!Array.isArray(error_paths) || error_paths.length > 64 || !error_paths.every(is_error_path)) return "error_paths";
  return null;
}

function matches(pattern, value) {
  return typeof value === "string" && pattern.test(value);
}

function is_site(site) {
  const found = site.length <= 255 && SITE.exec(site);
  return Boolean(found) && (found[1] === undefined || Number(found[1]) <= 65535);
}

function is_secret_name(name) {
  const words = String(name).replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase();
  return SECRET_NAME.test(words);
}

function is_geo_name(name) {
  return GEO_NAME.test(String(name).replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase());
}

function is_hidden_name(name) {
  return is_secret_name(name) || is_geo_name(name);
}

function is_place_with_coordinates(key, item) {
  if (!PLACE_NAME.test(String(key).toLowerCase())) return false;
  if (Array.isArray(item)) return item.every((part) => typeof part === "number") && is_coordinate_list(item.join(","));
  return typeof item === "string" && is_coordinate_list(item);
}

function is_secret_param(name) {
  let decoded = name;
  try { decoded = decodeURIComponent(name); } catch { /* A malformed escape is judged as written. */ }
  return is_hidden_name(decoded) || SECRET_PARAM.test(decoded.toLowerCase());
}

function unquote(value) {
  return /^(["']).*\1$/s.test(value) ? value.slice(1, -1) : value;
}

function requote(value) {
  return /^["']/.test(value) ? value[0] + REDACTED + value[0] : REDACTED;
}

function cut(text, limit) {
  return typeof text === "string" ? text.slice(0, limit) : text;
}

// Bridge fields arrive as a JSON object of scalars; `http_status` becomes a number so queries can compare it.
function error_fields(fields) {
  const out = {};
  let parsed = null;
  try { parsed = typeof fields === "string" && fields ? JSON.parse(fields) : null; } catch { return out; }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return out;
  for (const [key, value] of Object.entries(parsed).slice(0, 32)) {
    if (!ERROR_FIELD.test(key) || key === "error_kind" || key === "error_target") continue;
    if (typeof value === "string") out[key] = value.slice(0, STACK_LIMIT);
    else if (typeof value === "number" || typeof value === "boolean") out[key] = value;
  }
  if (typeof out.http_status === "string" && /^[0-9]{1,3}$/.test(out.http_status)) out.http_status = Number(out.http_status);
  return out;
}

// SDK console errors repeat what the app's bridge already reported; every other error keeps its real text.
function scrub_error(event, options) {
  const error = event.error;
  if (!error) return true;
  if (error.source === "console") return false;
  // `causes` is not modifiable: an error whose causes carry a credential or coordinates is dropped and sent
  // again through `addError`, redacted, with its causes in context. A copy is never re-emitted.
  const causes = Array.isArray(error.causes) ? error.causes : [];
  if (causes.some((cause) => rum_redact(cause?.message) !== cause?.message || rum_redact(cause?.stack) !== cause?.stack)) {
    if (!event.context?.rum_reemitted) reemit(event, causes);
    return false;
  }
  error.message = cut(rum_redact(error.message), MESSAGE_LIMIT);
  error.stack = cut(rum_redact(error.stack), STACK_LIMIT);
  error.handling_stack = cut(rum_redact(error.handling_stack), STACK_LIMIT);
  const input = event.context || {};
  const resource = error.resource;
  const reemitted_kind = input.rum_reemitted === true && input.error_kind === "uncaught";
  const kind = error.source === "custom" && (ERROR_KINDS.has(input.error_kind) || reemitted_kind) ? input.error_kind
    : resource ? (resource.status_code > 0 ? "server" : "transport")
      : error.source === "custom" ? "local" : "uncaught";
  const context = { ...input, error_kind: kind };
  if (resource) {
    if (Number.isInteger(resource.status_code)) context.http_status = resource.status_code;
    if (typeof resource.method === "string") context.http_method = resource.method;
    if (typeof resource.url === "string") context.url = resource.url = rum_redact(resource.url);
  }
  if (typeof context.url === "string") context.route = route_of(context.url, options);
  event.context = context;
  error.fingerprint = error_group(kind === "server" || kind === "transport"
    ? [kind, context.http_method, context.route, context.http_status]
    : kind === "uncaught" ? [kind, error.type, first_frame(error.stack)]
      : [kind, context.error_target, context.source_file, context.source_line, context.route]);
  return true;
}

// The copy of an error whose causes held something redacted: the SDK's manual error with the original kind and
// request fields, each cause's text in `context.causes`, and `rum_reemitted` so beforeSend never repeats it.
function reemit(event, causes) {
  const sdk = state.sdk;
  if (!sdk || typeof sdk.addError !== "function" || state.signed_out) return;
  const error = event.error;
  const resource = error.resource;
  const kind = resource ? (resource.status_code > 0 ? "server" : "transport")
    : error.source === "custom" && ERROR_KINDS.has(event.context?.error_kind) ? event.context.error_kind
      : error.source === "custom" ? "local" : "uncaught";
  const context = { ...(event.context || {}), error_kind: kind, rum_reemitted: true };
  if (resource) {
    if (Number.isInteger(resource.status_code)) context.http_status = resource.status_code;
    if (typeof resource.method === "string") context.http_method = resource.method;
    if (typeof resource.url === "string") context.url = resource.url;
  }
  context.causes = causes.slice(0, 8).map((cause) => ({
    message: cut(rum_redact(typeof cause?.message === "string" ? cause.message : ""), MESSAGE_LIMIT),
    stack: cut(rum_redact(typeof cause?.stack === "string" ? cause.stack : ""), STACK_LIMIT),
  }));
  const copy = new Error(cut(rum_redact(typeof error.message === "string" ? error.message : kind), MESSAGE_LIMIT));
  copy.name = typeof error.type === "string" && error.type ? error.type : "Error";
  copy.stack = cut(rum_redact(typeof error.stack === "string" ? error.stack : copy.message), STACK_LIMIT);
  const redacted = rum_redact_value(context);
  // Outside the SDK's own beforeSend call, so the manual error is not added while it is still assembling one.
  queueMicrotask(() => { try { sdk.addError(copy, redacted); } catch { /* A failed copy is dropped. */ } });
}

function error_group(parts) {
  let hash = 14695981039346656037n;
  for (const char of JSON.stringify(parts)) hash = BigInt.asUintN(64, (hash ^ BigInt(char.charCodeAt(0))) * 1099511628211n);
  return "browser:" + hash.toString(16).padStart(16, "0");
}

function is_error_path(path) {
  return typeof path === "string" && path.length <= 128 && /^\/api\/(?:[a-z0-9_-]+|\*)(?:\/(?:[a-z0-9_-]+|\*))*$/.test(path);
}

// The route template groups requests: a configured `error_paths` entry, else the path with id-like segments as `*`.
function route_of(value, options) {
  try {
    const origin = new URL(globalThis.location?.origin || "https://localhost");
    const url = new URL(value, origin);
    const template = (options?.error_paths || []).find((path) => is_error_path(path) && path_pattern(path).test(url.pathname));
    const path = template || url.pathname.split("/").map((segment) => (is_id_segment(segment) ? "*" : segment)).join("/");
    return url.origin === origin.origin ? path : url.origin + path;
  } catch { return null; }
}

function is_id_segment(segment) {
  return /^(?:[0-9]+|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{16,}|(?=[A-Za-z0-9_-]*[0-9])[A-Za-z0-9_-]{20,})$/i.test(segment);
}

// The first stack frame's location, its query cut, so one throw site groups whatever its message says.
function first_frame(stack) {
  for (const line of String(stack || "").split("\n").slice(1, 64)) {
    const frame = /([^\s()@]+?)(?:[?#][^\s():]*)?(:[0-9]+:[0-9]+|:wasm-function\[[0-9]+\]:0x[0-9a-f]+)\)?\s*$/.exec(line);
    if (frame) return frame[1] + frame[2];
  }
  return "";
}

function source_path(file) {
  if (typeof file !== "string" || file.length > 1024) return null;
  const match = /(?:^|\/)((?:webui|crates)\/[A-Za-z0-9_./-]+\.rs)$/.exec(file);
  return match && match[1].length <= 256 && !match[1].split("/").includes("..") ? match[1] : null;
}

function rust_stack(message, context) {
  return "RustClientError: " + message + (context.source_file
    ? `\n at ${context.error_target} (${context.source_file}:${context.source_line || 1}:${context.source_column || 1})` : "");
}

// Keep failures/slow operations and a bounded sample of known-origin trace links; exclude long-lived streams.
function keeps_resource(resource, context, options, trace) {
  if (!resource || typeof resource.url !== "string") return false;
  if (/^(?:blob|data):/i.test(resource.url)) return false;
  const status = resource.status_code;
  const request = resource.type === "fetch" || resource.type === "xhr";
  if ((request && status === 0 && !context?.isAborted) || (typeof status === "number" && status >= 400)) return true;
  // An event stream's entry appears only when it closes, so its duration says nothing.
  if (resource.type === "other" || is_long_lived(resource.url, options)) return false;
  return (typeof resource.duration === "number" && resource.duration >= SLOW_NANOSECONDS)
    || Boolean(trace && (trace.sampled || Math.random() < 0.1));
}

function is_trace_url(value, options) {
  if (state.signed_out || typeof state.user !== "string") return false;
  try {
    const origin = new URL(globalThis.location?.origin || `https://${globalThis.location?.host}/`);
    const url = new URL(value, origin);
    return url.protocol === "https:" && origin.protocol === "https:" && url.origin === origin.origin
      && !url.username && !url.password
      && !/%|(?:^|\/)(?:auth|login|logout|rum|healthz|readyz|metrics)(?:\/|$)/.test(url.pathname)
      && options?.trace_paths?.some((path) => url.pathname.startsWith(path));
  } catch { return false; }
}

function server_trace(url, context, options) {
  if (!options?.tracing_enabled || !is_trace_url(url, options)) return null;
  try {
    const response = context?.response;
    const final_url = response?.url || context?.xhr?.responseURL;
    if (final_url && !is_trace_url(final_url, options)) return null;
    const value = response?.headers?.get("traceparent") || context?.xhr?.getResponseHeader("traceparent");
    const match = /^00-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})$/.exec(value || "");
    if (!match || /^0+$/.test(match[1]) || /^0+$/.test(match[2])) return null;
    return { trace_id: match[1], span_id: match[2], sampled: (parseInt(match[3], 16) & 1) === 1 };
  } catch { return null; }
}

function is_long_lived(url, options) {
  const path = url.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/]*/i, "").split(/[?#]/)[0];
  return (options?.long_lived || []).some((pattern) => path_pattern(pattern).test(path));
}

// `*` stands for one path segment; a pattern matches the whole path.
function path_pattern(pattern) {
  let compiled = patterns.get(pattern);
  if (!compiled) {
    const body = pattern
      .split("*")
      .map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&"))
      .join("[^/]+");
    compiled = new RegExp(`^${body}$`);
    patterns.set(pattern, compiled);
  }
  return compiled;
}

// Name a click by the nearest `data-rum-action`, else by the SDK's own name for it, else by its tag.
function action_name(target, named) {
  let node = target && target.nodeType !== 1 ? target.parentElement : target;
  const element = node;
  for (; node && node.nodeType === 1; node = node.parentElement) {
    const name = node.getAttribute("data-rum-action");
    if (matches(ACTION_NAME, name)) return name;
  }
  if (typeof named === "string" && named.trim()) return cut(rum_redact(named), 256);
  return element && element.nodeType === 1 ? String(element.tagName).toLowerCase() : "unknown";
}
