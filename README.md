# moss

**M**edia **O**perations **S**erver **S**uite: a Plex/Jellyfin-style media server, designed to
run single-box first and as a distributed cloud system later.

moss owns the library (scan, catalog, metadata), users and auth, watch state, client profiles and
the API/UI. Probing, remuxing and HLS/DASH packaging belong to
[`vod`](../vod) (`github.com/kownip/vod`).

The contract between the two is in [docs/vod-contract.md](docs/vod-contract.md).
