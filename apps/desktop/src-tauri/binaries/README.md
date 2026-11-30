# binaries/

The desktop shell ships the `nexus` backend as a bundle resource, and Tauri fails
the build when `binaries/*` matches nothing. This placeholder keeps local builds
working; CI replaces the directory contents with the real binary:

```bash
cargo build --release -p nexus-cli
mkdir -p apps/desktop/src-tauri/binaries
cp target/release/nexus "$_"        # nexus.exe on Windows
npm run tauri build
```

At runtime the shell resolves the backend from `NEXUS_BIN`, the resource dir
(`nexus`, `bin/nexus`, `binaries/nexus`), the executable's directory, or
`target/{release,debug}/nexus`, and only spawns it when nothing is already
listening on the API port.
