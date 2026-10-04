# Patched librespot-discovery

This is the `librespot-discovery` 0.8.0 source from
<https://github.com/librespot-org/librespot>, vendored so the application can
bound the resources used by its local Spotify Connect HTTP listener.

Local security changes in `src/server.rs`:

- Limit request bodies to 64 KiB.
- Limit concurrent HTTP connections to 32 and close connections after a
  30-second deadline.
- Bound HTTP header/request-target buffering and apply a header-read timeout.
- Bound pending discovery events so credential transfers cannot grow an
  unbounded in-memory queue.
- Require a shared, expiring one-time pairing authorization before decoding
  credential payloads, and avoid logging request parameters or key material.

Upstream license and copyright are retained in `LICENSE`. Keep this patch small
and compare it against upstream before upgrading librespot.
