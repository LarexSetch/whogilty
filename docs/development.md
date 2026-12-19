# Development

## Tests

For development; needs Node.js 20+, because the build of the application includes the UI.

```bash
cargo test --workspace     # uses fake models
cd ui && npm test          # TypeScript type check
```

## Releases

Publishing a GitHub release (tag such as `v0.2.0`) runs `.github/workflows/release.yml`. In parallel, it builds
`whogilty-runner` for both platforms and attaches it to the release, and pushes the application image to
`ghcr.io/<owner>/whogilty` tagged `0.2.0`, `0.2`, `v0.2.0` and `latest` (pre-releases get only the version tags).
