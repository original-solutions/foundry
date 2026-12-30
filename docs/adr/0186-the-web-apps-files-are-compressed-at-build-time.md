# 186. The web app's files are compressed at build time

Status: accepted, 2026-12-31

## Context

The daemon sent each script and style of the web app as it is, about 2.0 MB on a first visit and again after each update. That is slow over a remote link and on a phone. With gzip it is about 0.6 MB.

Browsers offer Brotli only over HTTPS or on localhost, and the daemon serves plain HTTP on its Tailscale address. Compressing at run time costs time on the daemon's threads for each request, or needs a cache. `miniz_oxide`, the one deflate crate the workspace has, writes no gzip header or checksum.

## Decision

- `vite build` writes a gzip copy, `<name>.gz`, beside each `.js` and `.css` file in `dist/assets`. It reads each file back from disk, so the copy always holds the bytes that are embedded. The binary embeds both forms and grows by about 0.6 MB.
- `serve` sends the copy, with the plain file's content type, to a client whose `Accept-Encoding` names gzip with a weight above 0. Any other client gets the plain file. `*` is ignored.
- A file has a compressed form only when its copy is embedded. Both answers for such a file carry `Vary: Accept-Encoding`, so a cache never gives one client the other's form.
- `index.html`, fonts, images and API answers are not compressed.

## Code

- `crates/foundryd/src/api/assets.rs`: `serve`, `accepts_gzip`
- `web/vite.config.ts`: `gzipCopies`
- `crates/foundryd/tests/web_assets.rs`: `every_script_and_style_is_embedded_with_a_gzip_copy_of_the_same_bytes`
