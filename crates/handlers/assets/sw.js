const CACHE_PREFIX = "gatehouse-shell-";
const CACHE_NAME = "gatehouse-shell-v__GATEHOUSE_VERSION__";

const MUTABLE_NETWORK_FIRST = new Set([
  "/app.css",
  "/webui.js",
  "/webui_bg.wasm",
  "/manifest.webmanifest",
]);

const IMMUTABLE_CACHE_FIRST = new Set([
  "/favicon.svg",
  "/favicon.ico",
  "/icons/icon.svg",
  "/icons/icon-192.png",
  "/icons/icon-512.png",
  "/icons/apple-touch-icon.png",
  "/assets/fonts/inter-latin-wght-normal.woff2",
  "/assets/fonts/inter-latin-wght-italic.woff2",
]);

function isCacheable(response) {
  if (!response || !response.ok || response.type !== "basic") {
    return false;
  }
  const cacheControl = (response.headers.get("cache-control") || "").toLowerCase();
  if (cacheControl.includes("no-store")) {
    return false;
  }
  if (response.headers.has("set-cookie")) {
    return false;
  }
  return true;
}

function isAllowedTargetUrl(url) {
  return (
    typeof url === "string" &&
    (url === "/" || url === "/settings/me" || /^\/sessions\/[0-9a-fA-F-]+$/.test(url))
  );
}

self.addEventListener("install", (event) => {
  self.skipWaiting();
  event.waitUntil(
    caches.open(CACHE_NAME).then((cache) =>
      Promise.all(
        Array.from(IMMUTABLE_CACHE_FIRST).map((path) => cache.add(path).catch(() => {})),
      ),
    ),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((key) => key.startsWith(CACHE_PREFIX) && key !== CACHE_NAME)
            .map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || request.mode === "navigate") {
    return;
  }
  if (request.headers.has("authorization")) {
    return;
  }
  const url = new URL(request.url);
  if (url.origin !== self.location.origin || url.pathname.startsWith("/api/")) {
    return;
  }

  if (MUTABLE_NETWORK_FIRST.has(url.pathname)) {
    event.respondWith(
      fetch(request, { cache: "no-cache" })
        .then((response) => {
          if (isCacheable(response)) {
            const copy = response.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put(url.pathname, copy)).catch(() => {});
          }
          return response;
        })
        .catch(() =>
          caches.open(CACHE_NAME).then((cache) => cache.match(url.pathname)).then((hit) => {
            if (hit) {
              return hit;
            }
            throw new TypeError("Network request failed and asset not cached");
          }),
        ),
    );
    return;
  }

  if (IMMUTABLE_CACHE_FIRST.has(url.pathname)) {
    event.respondWith(
      caches.open(CACHE_NAME).then((cache) =>
        cache.match(url.pathname).then((cached) => {
          if (cached) {
            return cached;
          }
          return fetch(request).then((response) => {
            if (isCacheable(response)) {
              cache.put(url.pathname, response.clone()).catch(() => {});
            }
            return response;
          });
        }),
      ),
    );
  }
});

self.addEventListener("push", (event) => {
  let payload = {};
  if (event.data) {
    try {
      payload = event.data.json() || {};
    } catch {
      payload = {};
    }
  }
  const title =
    typeof payload.title === "string" && payload.title.trim().length > 0
      ? payload.title.slice(0, 120)
      : "Gatehouse";
  const body =
    typeof payload.body === "string" && payload.body.trim().length > 0
      ? payload.body.slice(0, 200)
      : "Session update";
  const targetUrl = isAllowedTargetUrl(payload.url) ? payload.url : "/";
  const tag =
    typeof payload.session_id === "string" && payload.session_id.length > 0
      ? `session:${payload.session_id}`
      : typeof payload.event_type === "string" && payload.event_type.length > 0
        ? `event:${payload.event_type}`
        : "gatehouse";

  event.waitUntil(
    self.registration.showNotification(title, {
      body,
      icon: "/icons/icon-192.png",
      badge: "/icons/icon-192.png",
      tag,
      data: { url: targetUrl },
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const rawUrl = event.notification && event.notification.data && event.notification.data.url;
  const targetUrl = isAllowedTargetUrl(rawUrl) ? rawUrl : "/";

  event.waitUntil(
    self.clients
      .matchAll({ type: "window", includeUncontrolled: true })
      .then((windowClients) => {
        for (const client of windowClients) {
          try {
            if (new URL(client.url).origin === self.location.origin) {
              return client.focus().then((focused) => {
                (focused || client).postMessage({
                  type: "gatehouse:navigate",
                  url: targetUrl,
                });
              });
            }
          } catch {
            // Ignore malformed client URLs.
          }
        }
        return self.clients.openWindow(targetUrl);
      }),
  );
});
