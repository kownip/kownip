# InfiniDysk, our fork

The engine crates of [InfiniDysk](https://github.com/infinidysk/infinidysk) (MIT, `LICENSE`) that moss's built-in Usenet
client uses. We own this copy: change it here.

- Imported 2026-12-10 from our fork at `ec0ec457`, which is upstream `f9fa64d5` plus three
  commits: `Vfs::open_meta_stream`, a shared segment cache, and a second look in memory before a fetch.
- Ten of the seventeen upstream crates came along. The app, web UI, mounts, WebDAV, health checks and Sonarr code did not.
- `crates/yenc/rapidyenc` is [rapidyenc](https://github.com/animetosho/rapidyenc) at `d223ecc9`, a submodule upstream and plain
  files here. Public domain or CC0; its `crcutil-1.0` is Apache 2.0, and its CRC folding code comes from zlib-ng (zlib).
- It is a Cargo workspace of its own, because its dependency versions and lints differ from moss's. `make check` in the
  repo root checks it too.

It goes away piece by piece: `TODO.md` U4 moves what is still used into `crates/usenet` and deletes this folder.
